// TASK-109：独立实现的批注行号重映射纯算法。
// 设计原则：
// 1. 若调用方传入 anchorLines，先校验其与 oldLines[start..end] 一致；
// 2. 剥离新旧文本的公共前后缀，精准圈定变动窗口；
// 3. 落在变动窗口之前的批注行号不变，落在之后的批注按总行数差精确平移；
// 4. 与变动窗口重叠时，仅在「新变动窗口」内做精确连续搜索，且要求锚定片段在
//    旧文本与新变动窗口中均唯一命中一次；命中 0 次、重复或已删除另一份副本时返回 null，
//    绝不把批注错贴到无关代码行。

export interface CommentLineAnchor {
  /** 1-based 起始行号（含）。 */
  startLine: number;
  /** 1-based 结束行号（含），单行批注时与 startLine 相同。 */
  endLine: number;
  /** 可选锚定原文行数组；若提供，须与 oldLines 对应区间一致。 */
  anchorLines?: string[];
}

export interface RemappedAnchor {
  startLine: number;
  endLine: number;
  confidence: 'exact' | 'relocated';
}

function countOccurrences(
  haystack: readonly string[],
  needle: readonly string[],
  from: number,
  toExclusive: number,
): { count: number; lastIndex: number } {
  const span = needle.length;
  if (span === 0 || toExclusive - from < span) {
    return { count: 0, lastIndex: -1 };
  }
  let count = 0;
  let lastIndex = -1;
  for (let i = from; i <= toExclusive - span; i += 1) {
    let same = true;
    for (let j = 0; j < span; j += 1) {
      if (haystack[i + j] !== needle[j]) {
        same = false;
        break;
      }
    }
    if (same) {
      count += 1;
      lastIndex = i;
      if (count > 1) {
        return { count, lastIndex };
      }
    }
  }
  return { count, lastIndex };
}

export function remapCommentLines(
  oldLines: readonly string[],
  newLines: readonly string[],
  anchor: CommentLineAnchor,
): RemappedAnchor | null {
  const start = Math.trunc(anchor.startLine);
  const end = Math.trunc(anchor.endLine);
  if (start < 1 || end < start || end > oldLines.length) {
    return null;
  }

  const anchorStart0 = start - 1;
  const anchorEnd0 = end; // 0-based exclusive
  const oldSlice = oldLines.slice(anchorStart0, anchorEnd0);
  if (anchor.anchorLines !== undefined) {
    if (
      anchor.anchorLines.length !== oldSlice.length
      || anchor.anchorLines.some((line, idx) => line !== oldSlice[idx])
    ) {
      return null;
    }
  }

  // 1) 剥离公共前缀与公共后缀，确定变动窗口 [prefix, oldMidEnd) -> [prefix, newMidEnd)
  let prefix = 0;
  const minLen = Math.min(oldLines.length, newLines.length);
  while (prefix < minLen && oldLines[prefix] === newLines[prefix]) {
    prefix += 1;
  }
  let suffix = 0;
  while (
    suffix < minLen - prefix
    && oldLines[oldLines.length - 1 - suffix] === newLines[newLines.length - 1 - suffix]
  ) {
    suffix += 1;
  }

  const oldMidStart = prefix;
  const oldMidEnd = oldLines.length - suffix;
  const newMidStart = prefix;
  const newMidEnd = newLines.length - suffix;

  // 2) 严格位于变动窗口之前：行号不变；若紧贴变动边界且旧文本中存在重复片段，拒绝猜测（如删除相邻两行相同 `return 0` 之一）。
  if (anchorEnd0 <= oldMidStart) {
    const touchesEditBoundary = anchorEnd0 === oldMidStart && oldMidStart < oldMidEnd;
    if (touchesEditBoundary && countOccurrences(oldLines, oldSlice, 0, oldLines.length).count > 1) {
      return null;
    }
    return { startLine: start, endLine: end, confidence: 'exact' };
  }

  // 3) 严格位于变动窗口之后：按行数净变化量精确平移；紧贴变动边界且重复时同样拒猜。
  if (anchorStart0 >= oldMidEnd) {
    const touchesEditBoundary = anchorStart0 === oldMidEnd && oldMidStart < oldMidEnd;
    if (touchesEditBoundary && countOccurrences(oldLines, oldSlice, 0, oldLines.length).count > 1) {
      return null;
    }
    const delta = newLines.length - oldLines.length;
    return {
      startLine: start + delta,
      endLine: end + delta,
      confidence: 'exact',
    };
  }

  // 4) 与变动窗口重叠：只在「新变动窗口」内搜索，并要求片段在旧文本中也唯一，
  //    杜绝删除函数 A 的 `return 0` 后误贴到未变动的函数 B 的 `return 0`。
  if (oldSlice.length === 0 || oldSlice.every((line) => line.trim() === '')) {
    return null;
  }
  const oldMatch = countOccurrences(oldLines, oldSlice, 0, oldLines.length);
  if (oldMatch.count !== 1) {
    return null;
  }
  const newMatch = countOccurrences(newLines, oldSlice, newMidStart, newMidEnd);
  if (newMatch.count !== 1 || newMatch.lastIndex < 0) {
    return null;
  }
  return {
    startLine: newMatch.lastIndex + 1,
    endLine: newMatch.lastIndex + oldSlice.length,
    confidence: 'relocated',
  };
}
