// TASK-109：独立实现的批注行号重映射纯算法。
// 设计原则：
// 1. 剥离新旧文本的公共前后缀，精准圈定变动窗口；
// 2. 落在变动窗口之前的批注行号不变，落在之后的批注按总行数差精确平移；
// 3. 与变动窗口重叠时，仅当锚定片段在新文本中「唯一精确命中一次」才重定位；
//    命中 0 次或多次（存在歧义）时返回 null，绝不把批注错贴到无关代码行。

export interface CommentLineAnchor {
  /** 1-based 起始行号（含）。 */
  startLine: number;
  /** 1-based 结束行号（含），单行批注时与 startLine 相同。 */
  endLine: number;
  /** 可选锚定原文行数组；若省略则由 oldLines[startLine-1..endLine] 推导。 */
  anchorLines?: string[];
}

export interface RemappedAnchor {
  startLine: number;
  endLine: number;
  confidence: 'exact' | 'relocated';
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

  // 1) 剥离公共前缀与公共后缀，确定变动窗口 [prefix, oldEnd) -> [prefix, newEnd)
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

  const oldMidStart = prefix; // 0-based inclusive
  const oldMidEnd = oldLines.length - suffix; // 0-based exclusive
  const anchorStart0 = start - 1;
  const anchorEnd0 = end; // 0-based exclusive

  // 2) 严格位于变动窗口之前：行号完全不变
  if (anchorEnd0 <= oldMidStart) {
    return { startLine: start, endLine: end, confidence: 'exact' };
  }

  // 3) 严格位于变动窗口之后：按行数净变化量精确平移
  if (anchorStart0 >= oldMidEnd) {
    const delta = newLines.length - oldLines.length;
    return {
      startLine: start + delta,
      endLine: end + delta,
      confidence: 'exact',
    };
  }

  // 4) 与变动窗口重叠：按锚定片段在新文本中做精确连续搜索，仅唯一命中时重定位
  const needle = anchor.anchorLines ?? oldLines.slice(anchorStart0, anchorEnd0);
  if (needle.length === 0 || needle.every((line) => line.trim() === '')) {
    return null;
  }
  const span = needle.length;
  if (span > newLines.length) {
    return null;
  }

  let matchedAt = -1;
  let matchCount = 0;
  for (let i = 0; i <= newLines.length - span; i += 1) {
    let same = true;
    for (let j = 0; j < span; j += 1) {
      if (newLines[i + j] !== needle[j]) {
        same = false;
        break;
      }
    }
    if (same) {
      matchCount += 1;
      matchedAt = i;
      if (matchCount > 1) {
        // 多次命中存在歧义，拒绝错位贴附
        return null;
      }
    }
  }

  if (matchCount !== 1 || matchedAt < 0) {
    return null;
  }
  return {
    startLine: matchedAt + 1,
    endLine: matchedAt + span,
    confidence: 'relocated',
  };
}
