// TASK-109：桌面端轻量只读多文件 Diff 视图与行级批注导出（零 Monaco，不从窗口派发）。

import { useEffect, useMemo, useState, type MouseEvent } from 'react';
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

function mergeStatusLabel(status: string | undefined, hasCandidate: boolean): string {
  if (status === 'merged') return '已并入';
  if (status === 'discarded') return '已丢弃';
  return hasCandidate ? '待合并' : '无候选改动';
}

async function copyText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // 浏览器安全上下文受限时回退到只读文本框手动复制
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
  const [manualCopyText, setManualCopyText] = useState('');
  const [boundSnap, setBoundSnap] = useState(() => ({
    nodeKey: `${runId}\0${nodeId}`,
    commit: artifacts.candidateCommit ?? '',
    diff: artifacts.diff,
  }));

  // 切换不同派发/节点时重置状态；同一节点刷新出新候选提交或 diff 时仅将旧批注逐条标为待核对，不影响刷新后新建的批注。
  useEffect(() => {
    const nextNodeKey = `${runId}\0${nodeId}`;
    const nextCommit = artifacts.candidateCommit ?? '';
    if (
      nextNodeKey === boundSnap.nodeKey
      && nextCommit === boundSnap.commit
      && artifacts.diff === boundSnap.diff
    ) {
      return;
    }
    const sameNode = nextNodeKey === boundSnap.nodeKey;
    setBoundSnap({ nodeKey: nextNodeKey, commit: nextCommit, diff: artifacts.diff });
    if (!sameNode) {
      setComments([]);
      setSelection(null);
      setDraftBody('');
      setManualCopyText('');
    } else {
      setSelection(null);
      setManualCopyText('');
      setComments((prev) => prev.map((item) => ({ ...item, stale: true })));
    }
  }, [runId, nodeId, artifacts.candidateCommit, artifacts.diff, boundSnap]);

  const cli = useMemo(() => worktreeCliCommands(runId, nodeId), [runId, nodeId]);
  const staleCount = useMemo(() => comments.filter((item) => item.stale).length, [comments]);

  const flashCopy = (label: string) => {
    setCopyFeedback(label);
    window.setTimeout(() => {
      setCopyFeedback((current) => (current === label ? '' : current));
    }, 2000);
  };

  const handleCopy = async (text: string, label: string) => {
    const ok = await copyText(text);
    if (ok) {
      setManualCopyText('');
      flashCopy(label);
    } else {
      setManualCopyText(text);
      flashCopy('无法自动写入剪贴板，请在下方文本框手动全选复制');
    }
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

  const handleSelectSideLine = (
    event: MouseEvent<HTMLButtonElement>,
    file: DiffFile,
    line: DiffLine,
    side: 'old' | 'new',
  ) => {
    const lineNo = side === 'old' ? line.oldLine : line.newLine;
    if (lineNo === null) return;
    const filePath = side === 'old' && file.oldPath !== '' ? file.oldPath : file.path;
    if (event.shiftKey && selection && selection.filePath === filePath && selection.side === side) {
      const startLine = Math.min(selection.startLine, lineNo);
      const endLine = Math.max(selection.endLine, lineNo);
      setSelection({ filePath, startLine, endLine, side });
      return;
    }
    // 切换目标行时保留尚未保存的草稿文字，避免误点丢失输入。
    setSelection({ filePath, startLine: lineNo, endLine: lineNo, side });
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
  const canMerge = hasCandidate && artifacts.mergeStatus !== 'merged' && artifacts.mergeStatus !== 'discarded';
  const canDiscard = worktree !== '' && artifacts.mergeStatus !== 'discarded';

  return (
    <div className="diff-viewer">
      {worktree !== '' && (
        <div className="diff-worktree-bar">
          <div className="diff-worktree-info">
            <span className="diff-worktree-status">{mergeStatusLabel(artifacts.mergeStatus, hasCandidate)}</span>
            {artifacts.branch && <span className="run-viewer-mono">分支 {artifacts.branch}</span>}
            {artifacts.candidateCommit && (
              <span className="run-viewer-mono">提交 {artifacts.candidateCommit.slice(0, 10)}</span>
            )}
            <span className="run-viewer-mono diff-worktree-path" title={worktree}>{worktree}</span>
          </div>
          {cli !== null && (canMerge || canDiscard) && (
            <div className="diff-worktree-actions">
              {canMerge && (
                <button
                  type="button"
                  className="btn small"
                  onClick={() => void handleCopy(cli.merge, '已复制合并命令')}
                >
                  复制合并命令
                </button>
              )}
              {canDiscard && (
                <button
                  type="button"
                  className="btn small"
                  onClick={() => void handleCopy(cli.discardPreview, '已复制清理命令')}
                >
                  复制清理命令
                </button>
              )}
            </div>
          )}
        </div>
      )}

      {files.length > 0 && (
        <div className="diff-toolbar">
          <span className="diff-toolbar-meta">
            共 {files.length} 个文件，点击旧/新行号写批注（按住 Shift 选行段）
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

      {manualCopyText !== '' && (
        <div className="diff-comment-editor">
          <div className="diff-comment-editor-head">
            <span>手动复制内容</span>
          </div>
          <textarea
            className="diff-comment-input run-viewer-mono"
            rows={4}
            readOnly
            value={manualCopyText}
            onFocus={(event) => event.currentTarget.select()}
          />
          <div className="diff-comment-editor-actions">
            <button type="button" className="btn small" onClick={() => setManualCopyText('')}>
              收起
            </button>
          </div>
        </div>
      )}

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
          <div className="diff-comment-list-title">
            批注清单 · {comments.length} 条（只读导出，不直接派发）
            {staleCount > 0 && ` · 其中 ${staleCount} 条来自刷新前，请核对行号或清空`}
          </div>
          {staleCount > 0 && (
            <div className="diff-toolbar-actions">
              <button
                type="button"
                className="btn small"
                onClick={() => {
                  setComments((prev) => prev.filter((item) => !item.stale));
                }}
              >
                清空过期批注
              </button>
            </div>
          )}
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
                              const oldPath = file.oldPath !== '' ? file.oldPath : file.path;
                              const selectedOld = selection !== null
                                && line.oldLine !== null
                                && selection.side === 'old'
                                && selection.filePath === oldPath
                                && line.oldLine >= selection.startLine
                                && line.oldLine <= selection.endLine;
                              const selectedNew = selection !== null
                                && line.newLine !== null
                                && selection.side === 'new'
                                && selection.filePath === file.path
                                && line.newLine >= selection.startLine
                                && line.newLine <= selection.endLine;
                              const selected = selectedOld || selectedNew;
                              const prefix = line.kind === 'add' ? '+' : line.kind === 'remove' ? '-' : line.kind === 'context' ? ' ' : '';
                              return (
                                <div
                                  key={`${hunkIdx}-${lineIdx}`}
                                  className={`diff-line diff-line-${line.kind}${selected ? ' selected' : ''}`}
                                >
                                  <div className="diff-line-no run-viewer-mono">
                                    <button
                                      type="button"
                                      className="diff-line-no-btn run-viewer-mono"
                                      disabled={line.oldLine === null}
                                      title={line.oldLine === null ? '' : '点击对旧行写批注'}
                                      onClick={(event) => handleSelectSideLine(event, file, line, 'old')}
                                    >
                                      {line.oldLine ?? ''}
                                    </button>
                                    <button
                                      type="button"
                                      className="diff-line-no-btn run-viewer-mono"
                                      disabled={line.newLine === null}
                                      title={line.newLine === null ? '' : '点击对新行写批注'}
                                      onClick={(event) => handleSelectSideLine(event, file, line, 'new')}
                                    >
                                      {line.newLine ?? ''}
                                    </button>
                                  </div>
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
