import { describe, expect, it } from 'vitest';
import { parseUnifiedDiff } from '../diff-parse';

describe('parseUnifiedDiff', () => {
  it('parses multi-file unified diffs with line numbers and counts', () => {
    const sample = [
      'diff --git a/src/app.ts b/src/app.ts',
      'index 1111111..2222222 100644',
      '--- a/src/app.ts',
      '+++ b/src/app.ts',
      '@@ -10,3 +10,4 @@ function run() {',
      ' const a = 1;',
      '-const b = 2;',
      '+const b = 3;',
      '+const c = 4;',
      ' return a + b;',
      'diff --git a/src/new.ts b/src/new.ts',
      'new file mode 100644',
      '--- /dev/null',
      '+++ b/src/new.ts',
      '@@ -0,0 +1,2 @@',
      '+export const ok = true;',
      '+export const n = 1;',
    ].join('\n');

    const files = parseUnifiedDiff(sample);
    expect(files).toHaveLength(2);

    const first = files[0];
    expect(first.path).toBe('src/app.ts');
    expect(first.status).toBe('modified');
    expect(first.addedCount).toBe(2);
    expect(first.removedCount).toBe(1);
    expect(first.hunks[0].lines.map((l) => [l.kind, l.oldLine, l.newLine])).toEqual([
      ['context', 10, 10],
      ['remove', 11, null],
      ['add', null, 11],
      ['add', null, 12],
      ['context', 12, 13],
    ]);

    const second = files[1];
    expect(second.path).toBe('src/new.ts');
    expect(second.status).toBe('added');
    expect(second.addedCount).toBe(2);
    expect(second.removedCount).toBe(0);
  });

  it('handles renamed files, binary markers, and empty input', () => {
    expect(parseUnifiedDiff('   \n')).toEqual([]);
    const renamed = parseUnifiedDiff([
      'diff --git a/old.png b/new.png',
      'rename from old.png',
      'rename to new.png',
      'Binary files a/old.png and b/new.png differ',
    ].join('\n'));
    expect(renamed).toHaveLength(1);
    expect(renamed[0].status).toBe('renamed');
    expect(renamed[0].oldPath).toBe('old.png');
    expect(renamed[0].path).toBe('new.png');
    expect(renamed[0].binary).toBe(true);
  });

  it('handles bare multi-file diffs, blank context lines, timestamps, Chinese escapes, and " b/" paths', () => {
    const bare = [
      '--- a/first.txt\t2026-12-29 10:00:00 +0800',
      '+++ b/first.txt\t2026-12-29 10:01:00 +0800',
      '@@ -1,3 +1,3 @@',
      '-old',
      '+new',
      '',
      ' tail',
      '--- a/second.txt',
      '+++ b/second.txt',
      '@@ -1 +1 @@',
      '-before',
      '+after',
    ].join('\n');
    const bareFiles = parseUnifiedDiff(bare);
    expect(bareFiles).toHaveLength(2);
    expect(bareFiles[0].path).toBe('first.txt');
    expect(bareFiles[0].status).toBe('modified');
    expect(bareFiles[0].addedCount).toBe(1);
    expect(bareFiles[0].removedCount).toBe(1);
    expect(bareFiles[0].hunks[0].lines[2]).toEqual({ kind: 'context', oldLine: 2, newLine: 2, text: '' });
    expect(bareFiles[1].path).toBe('second.txt');
    expect(bareFiles[1].addedCount).toBe(1);
    expect(bareFiles[1].removedCount).toBe(1);

    const special = parseUnifiedDiff([
      'diff --git a/dir b/file.txt b/dir b/file.txt',
      '--- a/dir b/file.txt',
      '+++ b/dir b/file.txt',
      '@@ -1 +1 @@',
      '-x',
      '+y',
      'diff --git "a/\\346\\226\\207\\346\\241\\243.md" "b/\\346\\226\\207\\346\\241\\243.md"',
      '--- "a/\\346\\226\\207\\346\\241\\243.md"',
      '+++ "b/\\346\\226\\207\\346\\241\\243.md"',
      '@@ -1 +1 @@',
      '-旧',
      '+新',
    ].join('\n'));
    expect(special).toHaveLength(2);
    expect(special[0].status).toBe('modified');
    expect(special[0].path).toBe('dir b/file.txt');
    expect(special[1].path).toBe('文档.md');
  });
});
