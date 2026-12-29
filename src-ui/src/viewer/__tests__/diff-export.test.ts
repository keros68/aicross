import { describe, expect, it } from 'vitest';
import { formatCommentsMarkdown, formatLineRange, worktreeCliCommands } from '../diff-export';

describe('diff-export', () => {
  it('formats single-line and multi-line comments with commit anchor for host handoff', () => {
    const md = formatCommentsMarkdown({
      runId: 'run-109',
      nodeId: 'n-exec',
      branch: 'aicross/run-109/n-exec',
      candidateCommit: 'abcdef1234567890',
      comments: [
        {
          id: '1',
          filePath: 'src/worktree.rs',
          startLine: 42,
          endLine: 42,
          side: 'new',
          body: '补充空分支检查',
        },
        {
          id: '2',
          filePath: 'src/dispatch.rs',
          startLine: 100,
          endLine: 105,
          side: 'old',
          body: '确认这里保留原有错误文案',
        },
      ],
    });

    expect(md).toContain('run-109');
    expect(md).toContain('aicross/run-109/n-exec');
    expect(md).toContain('abcdef123456');
    expect(md).toContain('1. `src/worktree.rs:L42`：补充空分支检查');
    expect(md).toContain('2. `src/dispatch.rs:L100-L105（旧行）`：确认这里保留原有错误文案');
    expect(formatLineRange({ filePath: 'a.ts', startLine: 3, endLine: 3, side: 'new' })).toBe('a.ts:L3');
  });

  it('produces copyable read-only CLI commands for merge and discard and rejects unsafe IDs', () => {
    const cli = worktreeCliCommands('r1', 'n1');
    expect(cli).not.toBeNull();
    expect(cli?.merge).toBe('aicross merge r1 n1');
    expect(cli?.discardPreview).toBe('aicross discard r1 n1');
    expect(cli?.discardConfirm).toBe('aicross discard r1 n1 --yes');
    expect(worktreeCliCommands('r 1', 'n1')).toBeNull();
    expect(worktreeCliCommands('r1', '--bad')).toBeNull();
    expect(worktreeCliCommands('r1', '$(whoami)')).toBeNull();
  });
});
