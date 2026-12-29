// TASK-109：轻量统一 diff 解析器（零外部依赖）。
// 支持 git diff（含 diff --git、---/+++、@@ hunk、新增/删除/重命名与二进制提示）。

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

function stripDiffPrefix(raw: string): string {
  const trimmed = raw.trim().replace(/^"(.*)"$/, '$1');
  if (trimmed === '/dev/null') return '';
  if (trimmed.startsWith('a/') || trimmed.startsWith('b/')) {
    return trimmed.slice(2);
  }
  return trimmed;
}

function parseGitHeaderPaths(line: string): [string, string] | null {
  const rest = line.slice('diff --git '.length);
  const match = rest.match(/^"?a\/(.+?)"?\s+"?b\/(.+?)"?$/);
  if (!match) return null;
  return [match[1], match[2]];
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
    // 跳过末尾空行（split('\n') 的尾部产物）
    if (i === rawLines.length - 1 && line === '') continue;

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
      continue;
    }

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
      file.oldPath = line.slice('rename from '.length).trim();
      file.status = 'renamed';
      continue;
    }
    if (line.startsWith('rename to ')) {
      const file = ensureFile();
      file.path = line.slice('rename to '.length).trim();
      file.status = 'renamed';
      continue;
    }
    if (line.startsWith('Binary files ') || line === 'GIT binary patch') {
      ensureFile().binary = true;
      continue;
    }
    if (line.startsWith('index ') || line.startsWith('old mode ') || line.startsWith('new mode ') || line.startsWith('similarity index ')) {
      continue;
    }

    if (line.startsWith('--- ') && currentHunk === null) {
      const oldPath = stripDiffPrefix(line.slice(4));
      const nextLine = rawLines[i + 1] ?? '';
      // 无 `diff --git` 头的裸 unified diff：遇到新的 `--- ` 开启新文件
      if (current === null || (current.hunks.length > 0 && nextLine.startsWith('+++ '))) {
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
        if (oldPath === '') {
          current.status = 'added';
        } else if (current.oldPath === '未命名文件') {
          current.oldPath = oldPath;
        }
      }
      continue;
    }

    if (line.startsWith('+++ ') && currentHunk === null) {
      const newPath = stripDiffPrefix(line.slice(4));
      const file = ensureFile(newPath || '未命名文件');
      if (newPath === '') {
        file.status = 'deleted';
        if (file.oldPath !== '') file.path = file.oldPath;
      } else {
        file.path = newPath;
        if (file.oldPath !== '' && file.oldPath !== newPath && file.status === 'modified') {
          file.status = 'renamed';
        }
      }
      continue;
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
        current.addedCount += 1;
      } else if (line.startsWith('-')) {
        currentHunk.lines.push({
          kind: 'remove',
          oldLine: oldCursor,
          newLine: null,
          text: line.slice(1),
        });
        oldCursor += 1;
        current.removedCount += 1;
      } else if (line.startsWith('\\')) {
        currentHunk.lines.push({
          kind: 'meta',
          oldLine: null,
          newLine: null,
          text: line,
        });
      } else if (line.startsWith(' ')) {
        currentHunk.lines.push({
          kind: 'context',
          oldLine: oldCursor,
          newLine: newCursor,
          text: line.slice(1),
        });
        oldCursor += 1;
        newCursor += 1;
      }
    }
  }

  return files;
}
