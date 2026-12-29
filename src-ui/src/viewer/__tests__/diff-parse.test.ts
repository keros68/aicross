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
});
