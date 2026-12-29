// TASK-109：审阅批注结构化修正指令导出与受控 worktree CLI 命令格式化。
// 窗口严守「只看与采纳，不在窗口内派发或合并」边界：所有动作只导出给宿主对话或终端执行。

export interface DiffComment {
  id: string;
  filePath: string;
  startLine: number;
  endLine: number;
  side: 'new' | 'old';
  body: string;
}

export interface CommentExportContext {
  runId: string;
  nodeId: string;
  branch?: string;
  candidateCommit?: string;
  comments: readonly DiffComment[];
}

export function formatLineRange(comment: Pick<DiffComment, 'filePath' | 'startLine' | 'endLine' | 'side'>): string {
  const suffix = comment.side === 'old' ? '（旧行）' : '';
  if (comment.startLine === comment.endLine) {
    return `${comment.filePath}:L${comment.startLine}${suffix}`;
  }
  return `${comment.filePath}:L${comment.startLine}-L${comment.endLine}${suffix}`;
}

export function formatCommentsMarkdown(ctx: CommentExportContext): string {
  if (ctx.comments.length === 0) return '';
  const header: string[] = [
    '请按以下行级审阅意见修改代码：',
    '',
    `- 派发：\`${ctx.runId}\` / 节点：\`${ctx.nodeId}\``,
  ];
  if (ctx.branch) {
    header.push(`- 分支：\`${ctx.branch}\``);
  }
  if (ctx.candidateCommit) {
    header.push(`- 候选提交：\`${ctx.candidateCommit.slice(0, 12)}\``);
  }
  header.push('');
  const items = ctx.comments.map((comment, index) => {
    const loc = formatLineRange(comment);
    const body = comment.body.trim().replace(/\r\n/g, '\n');
    return `${index + 1}. \`${loc}\`：${body}`;
  });
  return [...header, ...items].join('\n');
}

export interface WorktreeCliCommands {
  merge: string;
  discardPreview: string;
  discardConfirm: string;
}

// 安全无须引号的参数：以字母或数字开头（防止以 `-` 开头被 CLI 解析为选项）。
const SAFE_CLI_ARG_RE = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;

function formatCliArg(value: string): string {
  const cleaned = value.replace(/[\r\n\0]/g, '');
  if (SAFE_CLI_ARG_RE.test(cleaned)) {
    return cleaned;
  }
  // 含特殊字符或以 `-` 开头时用双引号包裹并转义反斜杠与双引号（兼容 PowerShell / bash / cmd）。
  const escaped = cleaned.replace(/\\/g, '\\\\').replace(/"/g, '\\"');
  return `"${escaped}"`;
}

export function worktreeCliCommands(runId: string, nodeId: string): WorktreeCliCommands {
  const r = formatCliArg(runId);
  const n = formatCliArg(nodeId);
  return {
    merge: `aicross merge ${r} ${n}`,
    discardPreview: `aicross discard ${r} ${n}`,
    discardConfirm: `aicross discard ${r} ${n} --yes`,
  };
}
