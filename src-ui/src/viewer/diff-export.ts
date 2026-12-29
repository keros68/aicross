// TASK-109：审阅批注结构化修正指令导出与受控 worktree CLI 命令格式化。
// 窗口严守「只看与采纳，不在窗口内派发或合并」边界：所有动作只导出给宿主对话或终端执行。

export interface DiffComment {
  id: string;
  filePath: string;
  startLine: number;
  endLine: number;
  side: 'new' | 'old';
  body: string;
  stale?: boolean;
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

// 严格白名单：只为纯安全标识符生成可复制 CLI 命令，杜绝任何 shell 元字符注入或 `-` 选项注入。
const SAFE_CLI_ARG_RE = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;

export function worktreeCliCommands(runId: string, nodeId: string): WorktreeCliCommands | null {
  if (!SAFE_CLI_ARG_RE.test(runId) || !SAFE_CLI_ARG_RE.test(nodeId)) {
    return null;
  }
  return {
    merge: `aicross merge ${runId} ${nodeId}`,
    discardPreview: `aicross discard ${runId} ${nodeId}`,
    discardConfirm: `aicross discard ${runId} ${nodeId} --yes`,
  };
}
