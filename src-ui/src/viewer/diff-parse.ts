// TASK-109：轻量统一 diff 解析器（零外部依赖）。
// 支持 git diff 与无 `diff --git` 头的裸多文件 unified diff：
// - 按 hunk 声明的 oldCount/newCount 精确收束 hunk，正确切分后续文件；
// - 支持空上下文行、带 `\t<timestamp>` 的文件头、Git C 风格八进制 UTF-8 路径解码；
// - 避免路径含 ` b/` 时误判重命名。

export type DiffLineKind = 'context' | 'add' | 'remove' | 'meta';

export interface DiffLine {
  kind: DiffLineKind;
  oldLine: number | null;
  newLine: number | null;
  text: string;
}

export interface DiffHunk {
  header: string;
  oldStart: number;
  oldCount: number;
  newStart: number;
  newCount: number;
  lines: DiffLine[];
}

export type DiffFileStatus = 'modified' | 'added' | 'deleted' | 'renamed';

export interface DiffFile {
  path: string;
  oldPath: string;
  status: DiffFileStatus;
  addedCount: number;
  removedCount: number;
  binary: boolean;
  hunks: DiffHunk[];
}

const HUNK_HEADER_RE = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(.*)$/;

/** 解码 Git C 风格转义路径（如 `"a/\346\226\207\346\241\243.md"` → `a/文档.md`），完整保留非 BMP Unicode 码点。 */
export function unescapeGitPath(raw: string): string {
  const trimmed = raw.trim();
  if (!(trimmed.startsWith('"') && trimmed.endsWith('"') && trimmed.length >= 2)) {
    return trimmed;
  }
  const inner = trimmed.slice(1, -1);
  const bytes: number[] = [];
  const encoder = new TextEncoder();
  let literal = '';
  const flushLiteral = () => {
    if (literal === '') return;
    for (const b of encoder.encode(literal)) {
      bytes.push(b);
    }
    literal = '';
  };
  for (let i = 0; i < inner.length; i += 1) {
    const ch = inner[i];
    if (ch === '\\' && i + 1 < inner.length) {
      const next = inner[i + 1];
      if (next >= '0' && next <= '7') {
        flushLiteral();
        let oct = next;
        let consumed = 1;
        while (
          consumed < 3
          && i + 1 + consumed < inner.length
          && inner[i + 1 + consumed] >= '0'
          && inner[i + 1 + consumed] <= '7'
        ) {
          oct += inner[i + 1 + consumed];
          consumed += 1;
        }
        bytes.push(Number.parseInt(oct, 8) & 0xff);
        i += consumed;
        continue;
      }
      const map: Record<string, number> = {
        n: 0x0a,
        r: 0x0d,
        t: 0x09,
        '"': 0x22,
        '\\': 0x5c,
      };
      if (next in map) {
        flushLiteral();
        bytes.push(map[next]);
        i += 1;
        continue;
      }
    }
    literal += ch;
  }
  flushLiteral();
  return new TextDecoder('utf-8', { fatal: false }).decode(new Uint8Array(bytes));
}

function stripDiffPrefix(raw: string): string {
  // 去掉裸 diff 中 `\t2026-12-29 ...` 时间戳后缀
  const withoutTab = raw.includes('\t') ? raw.slice(0, raw.indexOf('\t')) : raw;
  const decoded = unescapeGitPath(withoutTab.trim());
  if (decoded === '/dev/null') return '';
  if (decoded.startsWith('a/') || decoded.startsWith('b/')) {
    return decoded.slice(2);
  }
  return decoded;
}

function parseGitHeaderPaths(line: string): [string, string] | null {
  const rest = line.slice('diff --git '.length).trim();
  // 处理带引号的 `"a/..." "b/..."`
  if (rest.startsWith('"')) {
    let idx = 1;
    while (idx < rest.length) {
      if (rest[idx] === '\\') {
        idx += 2;
        continue;
      }
      if (rest[idx] === '"') {
        idx += 1;
        break;
      }
      idx += 1;
    }
    const left = unescapeGitPath(rest.slice(0, idx));
    const right = unescapeGitPath(rest.slice(idx).trim());
    const oldP = left.startsWith('a/') ? left.slice(2) : left;
    const newP = right.startsWith('b/') ? right.slice(2) : right;
    if (oldP && newP) return [oldP, newP];
  }
  // 优先检查无重命名时的精确对称切分（解决路径本身包含 ` b/` 的歧义）
  if (rest.startsWith('a/')) {
    const marker = ' b/';
    let pos = rest.indexOf(marker);
    while (pos !== -1) {
      const left = rest.slice(2, pos);
      const right = rest.slice(pos + marker.length);
      if (left === right) {
        return [left, right];
      }
      pos = rest.indexOf(marker, pos + 1);
    }
    const lastPos = rest.lastIndexOf(marker);
    if (lastPos !== -1) {
      return [rest.slice(2, lastPos), rest.slice(lastPos + marker.length)];
    }
  }
  return null;
}

export function parseUnifiedDiff(diffText: string): DiffFile[] {
  const normalized = diffText.replace(/\r\n/g, '\n');
  if (normalized.trim() === '') return [];

  const rawLines = normalized.split('\n');
  const files: DiffFile[] = [];
  let current: DiffFile | null = null;
  let currentHunk: DiffHunk | null = null;
  let oldCursor = 0;
  let newCursor = 0;
  let oldRemaining = 0;
  let newRemaining = 0;

  const ensureFile = (fallbackPath = '未命名文件'): DiffFile => {
    if (current) return current;
    current = {
      path: fallbackPath,
      oldPath: fallbackPath,
      status: 'modified',
      addedCount: 0,
      removedCount: 0,
      binary: false,
      hunks: [],
    };
    files.push(current);
    return current;
  };

  for (let i = 0; i < rawLines.length; i += 1) {
    const line = rawLines[i];
    if (i === rawLines.length - 1 && line === '') continue;

    // 当前 hunk 声明的行数已全部消费完，且下一行不是 `\ No newline...` 时关闭 hunk
    if (currentHunk !== null && oldRemaining <= 0 && newRemaining <= 0 && !line.startsWith('\\')) {
      currentHunk = null;
    }

    if (line.startsWith('diff --git ')) {
      const parsed = parseGitHeaderPaths(line);
      const oldPath = parsed?.[0] ?? '未命名文件';
      const newPath = parsed?.[1] ?? oldPath;
      current = {
        path: newPath,
        oldPath,
        status: oldPath !== newPath ? 'renamed' : 'modified',
        addedCount: 0,
        removedCount: 0,
        binary: false,
        hunks: [],
      };
      files.push(current);
      currentHunk = null;
      oldRemaining = 0;
      newRemaining = 0;
      continue;
    }

    if (currentHunk === null) {
      if (line.startsWith('new file mode ')) {
        ensureFile().status = 'added';
        continue;
      }
      if (line.startsWith('deleted file mode ')) {
        ensureFile().status = 'deleted';
        continue;
      }
      if (line.startsWith('rename from ')) {
        const file = ensureFile();
        file.oldPath = unescapeGitPath(line.slice('rename from '.length).trim());
        file.status = 'renamed';
        continue;
      }
      if (line.startsWith('rename to ')) {
        const file = ensureFile();
        file.path = unescapeGitPath(line.slice('rename to '.length).trim());
        file.status = 'renamed';
        continue;
      }
      if (line.startsWith('Binary files ') || line === 'GIT binary patch') {
        ensureFile().binary = true;
        continue;
      }
      if (
        line.startsWith('index ')
        || line.startsWith('old mode ')
        || line.startsWith('new mode ')
        || line.startsWith('similarity index ')
      ) {
        continue;
      }

      if (line.startsWith('--- ')) {
        const oldPath = stripDiffPrefix(line.slice(4));
        const nextLine = rawLines[i + 1] ?? '';
        const startsBareFile = current === null
          || (current.hunks.length > 0 && nextLine.startsWith('+++ '))
          || (current.binary && nextLine.startsWith('+++ '));
        if (startsBareFile) {
          current = {
            path: oldPath || '未命名文件',
            oldPath: oldPath || '',
            status: oldPath === '' ? 'added' : 'modified',
            addedCount: 0,
            removedCount: 0,
            binary: false,
            hunks: [],
          };
          files.push(current);
        } else {
          const file = ensureFile(oldPath || '未命名文件');
          if (oldPath === '') {
            file.status = 'added';
          } else {
            file.oldPath = oldPath;
          }
        }
        continue;
      }

      if (line.startsWith('+++ ')) {
        const newPath = stripDiffPrefix(line.slice(4));
        const file = ensureFile(newPath || '未命名文件');
        if (newPath === '') {
          file.status = 'deleted';
          if (file.oldPath !== '') file.path = file.oldPath;
        } else {
          file.path = newPath;
          if (file.oldPath !== '' && file.oldPath !== newPath && file.status === 'modified') {
            file.status = 'renamed';
          } else if (file.oldPath === newPath && file.status === 'renamed') {
            file.status = 'modified';
          }
        }
        continue;
      }
    }

    const hunkMatch = line.match(HUNK_HEADER_RE);
    if (hunkMatch) {
      const file = ensureFile();
      const oldStart = Number(hunkMatch[1]);
      const oldCount = hunkMatch[2] === undefined ? 1 : Number(hunkMatch[2]);
      const newStart = Number(hunkMatch[3]);
      const newCount = hunkMatch[4] === undefined ? 1 : Number(hunkMatch[4]);
      currentHunk = {
        header: line,
        oldStart,
        oldCount,
        newStart,
        newCount,
        lines: [],
      };
      file.hunks.push(currentHunk);
      oldCursor = oldStart;
      newCursor = newStart;
      oldRemaining = oldCount;
      newRemaining = newCount;
      continue;
    }

    if (currentHunk !== null && current !== null) {
      if (line.startsWith('+')) {
        currentHunk.lines.push({
          kind: 'add',
          oldLine: null,
          newLine: newCursor,
          text: line.slice(1),
        });
        newCursor += 1;
        newRemaining -= 1;
        current.addedCount += 1;
      } else if (line.startsWith('-')) {
        currentHunk.lines.push({
          kind: 'remove',
          oldLine: oldCursor,
          newLine: null,
          text: line.slice(1),
        });
        oldCursor += 1;
        oldRemaining -= 1;
        current.removedCount += 1;
      } else if (line.startsWith('\\')) {
        currentHunk.lines.push({
          kind: 'meta',
          oldLine: null,
          newLine: null,
          text: line,
        });
      } else if (line.startsWith(' ') || (line === '' && oldRemaining > 0 && newRemaining > 0)) {
        currentHunk.lines.push({
          kind: 'context',
          oldLine: oldCursor,
          newLine: newCursor,
          text: line.startsWith(' ') ? line.slice(1) : '',
        });
        oldCursor += 1;
        newCursor += 1;
        oldRemaining -= 1;
        newRemaining -= 1;
      }
    }
  }

  return files;
}
