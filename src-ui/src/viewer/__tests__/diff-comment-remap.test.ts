import { describe, expect, it } from 'vitest';
import { remapCommentLines } from '../diff-comment-remap';

describe('remapCommentLines', () => {
  it('keeps lines before edited window unchanged and shifts lines after window', () => {
    const oldLines = ['a', 'b', 'c', 'd', 'e'];
    const newLines = ['a', 'b', 'c1', 'c2', 'c3', 'd', 'e'];

    expect(remapCommentLines(oldLines, newLines, { startLine: 1, endLine: 2 })).toEqual({
      startLine: 1,
      endLine: 2,
      confidence: 'exact',
    });

    expect(remapCommentLines(oldLines, newLines, { startLine: 4, endLine: 5 })).toEqual({
      startLine: 6,
      endLine: 7,
      confidence: 'exact',
    });
  });

  it('relocates anchor inside edited window only when uniquely matched', () => {
    const oldLines = ['head', 'const target = 42;', 'mid', 'tail'];
    const newLines = ['head', 'const added = 1;', 'const added2 = 2;', 'const target = 42;', 'tail'];

    expect(remapCommentLines(oldLines, newLines, { startLine: 2, endLine: 2 })).toEqual({
      startLine: 4,
      endLine: 4,
      confidence: 'relocated',
    });
  });

  it('refuses misplacement by returning null on ambiguous duplicate matches or deleted lines', () => {
    const oldLines = ['head', 'pre', 'return ok;', 'post', 'tail'];
    const duplicated = ['head', 'changed-pre', 'return ok;', 'other', 'return ok;', 'changed-post', 'tail'];
    const deleted = ['head', 'pre', 'return err;', 'post', 'tail'];

    expect(remapCommentLines(oldLines, duplicated, { startLine: 3, endLine: 3 })).toBeNull();
    expect(remapCommentLines(oldLines, deleted, { startLine: 3, endLine: 3 })).toBeNull();
    expect(remapCommentLines(oldLines, deleted, { startLine: 0, endLine: 1 })).toBeNull();
    expect(remapCommentLines(oldLines, deleted, { startLine: 2, endLine: 9 })).toBeNull();

    // 盲审反例：删除函数 A 中的 `return x;`，绝不能重定位到函数 B 里未变动的另一处 `return x;`
    const twoFuncsOld = ['f{', 'return x;', '}', 'g{', 'return x;', '}'];
    const twoFuncsNew = ['f{', '}', 'g{', 'return x;', '}'];
    expect(remapCommentLines(twoFuncsOld, twoFuncsNew, { startLine: 2, endLine: 2 })).toBeNull();

    // 盲审反例 2：相邻两行重复 `return 0` 删除其中一行，边界重映射必须拒猜返回 null
    const adjDupOld = ['A', 'return 0', 'return 0', 'B'];
    const adjDupNew = ['A', 'return 0', 'B'];
    expect(remapCommentLines(adjDupOld, adjDupNew, { startLine: 2, endLine: 2 })).toBeNull();

    // 传入与旧文本不符的 anchorLines 时必须拒配
    expect(remapCommentLines(oldLines, oldLines, { startLine: 1, endLine: 1, anchorLines: ['wrong'] })).toBeNull();
  });
});
