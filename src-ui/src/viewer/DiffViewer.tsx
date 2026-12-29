// TASK-109：桌面端轻量只读多文件 Diff 视图与行级批注导出（零 Monaco，不从窗口派发）。

import { useMemo, useState, type MouseEvent } from 'react';
import type { RunViewArtifacts } from '../tauri';
import { parseUnifiedDiff, type DiffFile, type DiffLine } from './diff-parse';
import {
  formatCommentsMarkdown,
  formatLineRange,
  worktreeCliCommands,
  type DiffComment,
} from './diff-export';

interface Props {
  runId: string;
  nodeId: string;
  artifacts: RunViewArtifacts;
}

interface PendingSelection {
  filePath: string;
  startLine: number;
  endLine: number;
  side: 'new' | 'old';
}

function fileStatusLabel(status: DiffFile['status']): string {
  if (status === 'added') return '新增';
  if (status === 'deleted') return '删除';
  if (status === 'renamed') return '重命名';
  return '修改';
}

function mergeStatusLabel(status: string | undefined): string {
  if (status === 'merged') return '已并入';
  if (status === 'discarded') return '已丢弃';
  return '待合并';
}

async function copyText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // 浏览器安全上下文受限时静默回退
  }
  return false;
}

export function DiffViewer({ runId, nodeId, artifacts }: Props) {
  const files = useMemo(() => parseUnifiedDiff(artifacts.diff), [artifacts.diff]);
  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({});
  const [selection, setSelection] = useState<PendingSelection | null>(null);
  const [draftBody, setDraftBody] = useState('');
  const [comments, setComments] = useState<DiffComment[]>([]);
  const [copyFeedback, setCopyFeedback] = useState('');

  const cli = useMemo(() => worktreeCliCommands(runId, nodeId), [runId, nodeId]);

  const flashCopy = (label: string) => {
    setCopyFeedback(label);
    window.setTimeout(() => {
      setCopyFeedback((current) => (current === label ? '' : current));
    }, 2000);
  };

  const handleCopy = async (text: string, label: string) => {
    const ok = await copyText(text);
    flashCopy(ok ? label : '复制失败，请手动选中复制');
  };

  const toggleFile = (path: string) => {
    setCollapsed((prev) => ({ ...prev, [path]: !prev[path] }));
  };

  const setAllCollapsed = (next: boolean) => {
    const map: Record<string, boolean> = {};
    for (const file of files) {
      map[file.path] = next;
    }
    setCollapsed(map);
  };

  const handleSelectLine = (
    event: MouseEvent<HTMLButtonElement>,
    filePath: string,
    line: DiffLine,
  ) => {
    const lineNo = line.newLine ?? line.oldLine;
    if (lineNo === null) return;
    const side: 'new' | 'old' = line.newLine !== null ? 'new' : 'old';
    if (event.shiftKey && selection && selection.filePath === filePath && selection.side === side) {
      const startLine = Math.min(selection.startLine, lineNo);
      const endLine = Math.max(selection.endLine, lineNo);
      setSelection({ filePath, startLine, endLine, side });
      return;
    }
    setSelection({ filePath, startLine: lineNo, endLine: lineNo, side });
    setDraftBody('');
  };

  const handleSaveComment = () => {
    if (!selection) return;
    const body = draftBody.trim();
    if (body === '') return;
    const next: DiffComment = {
      id: `${selection.filePath}:${selection.side}:${selection.startLine}-${selection.endLine}:${Date.now()}`,
      filePath: selection.filePath,
      startLine: selection.startLine,
      endLine: selection.endLine,
      side: selection.side,
      body,
    };
    setComments((prev) => [...prev, next]);
    setSelection(null);
    setDraftBody('');
  };

  const handleRemoveComment = (id: string) => {
    setComments((prev) => prev.filter((item) => item.id !== id));
  };

  const exportMarkdown = useMemo(
    () => formatCommentsMarkdown({
      runId,
      nodeId,
      branch: artifacts.branch,
      candidateCommit: artifacts.candidateCommit,
      comments,
    }),
    [runId, nodeId, artifacts.branch, artifacts.candidateCommit, comments],
  );

  const worktree = artifacts.worktree ?? '';
  const hasCandidate = Boolean(artifacts.candidateCommit);

  return (
    <div className="diff-viewer">
      {worktree !== '' && (
        <div className="diff-worktree-bar">
          <div className="diff-worktree-info">
            <span className="diff-worktree-status">{mergeStatusLabel(artifacts.mergeStatus)}</span>
            {artifacts.branch && <span className="run-viewer-mono">分支 {artifacts.branch}</span>}
            {artifacts.candidateCommit && (
              <span className="run-viewer-mono">提交 {artifacts.candidateCommit.slice(0, 10)}</span>
            )}
            <span className="run-viewer-mono diff-worktree-path" title={worktree}>{worktree}</span>
          </div>
          {hasCandidate && artifacts.mergeStatus !== 'merged' && artifacts.mergeStatus !== 'discarded' && (
            <div className="diff-worktree-actions">
              <button
                type="button"
                className="btn small"
                onClick={() => void handleCopy(cli.merge, '已复制合并命令')}
              >
                复制合并命令
              </button>
              <button
                type="button"
                className="btn small"
                onClick={() => void handleCopy(cli.discardPreview, '已复制清理命令')}
              >
                复制清理命令
              </button>
            </div>
          )}
        </div>
      )}

      {files.length > 0 && (
        <div className="diff-toolbar">
          <span className="diff-toolbar-meta">
            共 {files.length} 个文件，点击行号写批注（按住 Shift 选行段）
          </span>
          <div className="diff-toolbar-actions">
            <button type="button" className="btn small" onClick={() => setAllCollapsed(false)}>
              展开全部
            </button>
            <button type="button" className="btn small" onClick={() => setAllCollapsed(true)}>
              收起全部
            </button>
            {comments.length > 0 && (
              <button
                type="button"
                className="btn small"
                onClick={() => void handleCopy(exportMarkdown, '已复制修正指令')}
              >
                复制修正指令（{comments.length}）
              </button>
            )}
          </div>
        </div>
      )}

      {copyFeedback !== '' && <div className="diff-copy-feedback">{copyFeedback}</div>}

      {selection !== null && (
        <div className="diff-comment-editor">
          <div className="diff-comment-editor-head">
            <span className="run-viewer-mono">{formatLineRange(selection)}</span>
          </div>
          <textarea
            className="diff-comment-input"
            rows={2}
            value={draftBody}
            onChange={(event) => setDraftBody(event.target.value)}
            placeholder="输入修改说明，复制后粘贴回宿主对话发起修改"
          />
          <div className="diff-comment-editor-actions">
            <button
              type="button"
              className="btn small"
              disabled={draftBody.trim() === ''}
              onClick={handleSaveComment}
            >
              保存批注
            </button>
            <button
              type="button"
              className="btn small"
              onClick={() => {
                setSelection(null);
                setDraftBody('');
              }}
            >
              取消
            </button>
          </div>
        </div>
      )}

      {comments.length > 0 && (
        <div className="diff-comment-list">
          <div className="diff-comment-list-title">批注清单 · {comments.length} 条（只读导出，不直接派发）</div>
          <ul>
            {comments.map((comment) => (
              <li key={comment.id} className="diff-comment-item">
                <span className="run-viewer-mono diff-comment-loc">{formatLineRange(comment)}</span>
                <span className="diff-comment-body">{comment.body}</span>
                <button
                  type="button"
                  className="btn small"
                  onClick={() => handleRemoveComment(comment.id)}
                >
                  删除
                </button>
              </li>
            ))}
          </ul>
        </div>
      )}

      {files.length === 0 ? (
        <pre>{artifacts.diff || '无文件改动'}</pre>
      ) : (
        <div className="diff-file-list">
          {files.map((file) => {
            const isCollapsed = collapsed[file.path] === true;
            return (
              <div key={`${file.oldPath}->${file.path}`} className="diff-file">
                <button
                  type="button"
                  className="diff-file-head"
                  aria-expanded={!isCollapsed}
                  onClick={() => toggleFile(file.path)}
                >
                  <span className="diff-file-chevron">{isCollapsed ? '▸' : '▾'}</span>
                  <span className="diff-file-status">{fileStatusLabel(file.status)}</span>
                  <span className="run-viewer-mono diff-file-path">
                    {file.status === 'renamed' ? `${file.oldPath} → ${file.path}` : file.path}
                  </span>
                  <span className="run-viewer-mono diff-file-stats">
                    <span className="diff-stat-add">+{file.addedCount}</span>
                    {' '}
                    <span className="diff-stat-del">-{file.removedCount}</span>
                  </span>
                </button>
                {!isCollapsed && (
                  <div className="diff-file-body">
                    {file.binary ? (
                      <div className="diff-binary-note">二进制文件改动，省略内容展示</div>
                    ) : (
                      file.hunks.map((hunk, hunkIdx) => (
                        <div key={`${file.path}-hunk-${hunkIdx}`} className="diff-hunk">
                          <div className="diff-hunk-header run-viewer-mono">{hunk.header}</div>
                          <div className="diff-hunk-lines">
                            {hunk.lines.map((line, lineIdx) => {
                              const lineNo = line.newLine ?? line.oldLine;
                              const lineSide: 'new' | 'old' = line.newLine !== null ? 'new' : 'old';
                              const selected = selection !== null
                                && lineNo !== null
                                && selection.filePath === file.path
                                && selection.side === lineSide
                                && lineNo >= selection.startLine
                                && lineNo <= selection.endLine;
                              const prefix = line.kind === 'add' ? '+' : line.kind === 'remove' ? '-' : line.kind === 'context' ? ' ' : '';
                              return (
                                <div
                                  key={`${hunkIdx}-${lineIdx}`}
                                  className={`diff-line diff-line-${line.kind}${selected ? ' selected' : ''}`}
                                >
                                  <button
                                    type="button"
                                    className="diff-line-no run-viewer-mono"
                                    disabled={lineNo === null}
                                    title={lineNo === null ? '' : '点击对该行写批注'}
                                    onClick={(event) => handleSelectLine(event, file.path, line)}
                                  >
                                    <span>{line.oldLine ?? ''}</span>
                                    <span>{line.newLine ?? ''}</span>
                                  </button>
                                  <span className="diff-line-sign run-viewer-mono">{prefix}</span>
                                  <span className="diff-line-code run-viewer-mono">{line.text}</span>
                                </div>
                              );
                            })}
                          </div>
                        </div>
                      ))
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
