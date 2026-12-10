// Home.tsx — 「协作记录」页（TASK-40；fix-49、fix-51-r1 改为工具行分段筛选 + 数字条 + 白卡表格：
// 时间 / 模式 / 任务 / 状态）。点一行进入查看页，查看页「返回」回到这里。列表由外壳读取并轮询
// （use-run-list.ts），这里只显示；不派发、不改文件。

import { useEffect, useState } from 'react';
import type { RunList } from './use-run-list';
import { runStatusLabel, runStatusTone } from './run-view';
import {
  filterRuns,
  formatStartedAt,
  homeEmptyText,
  listNodeLabel,
  listNodeTone,
  runRowCells,
  runsOverview,
  type RunFilter,
} from './run-list';
import { MODE_ICONS, modeKind } from '../config/mode-kind';
import { Icon } from '../components/common/Icon';
import { StatCards } from '../components/common/StatCards';
import './Home.css';

interface Props {
  /** 导航切到「协作记录」时为 true；切到时立即重读一次。 */
  active: boolean;
  list: RunList;
  /** 顶栏「刷新」的计数，变化时立即重读。 */
  refreshKey: number;
  /** 刷新触发的读取结束后回报（key 为本次 refreshKey），顶栏据此停止转圈。 */
  onRefreshDone: (key: number, ok: boolean) => void;
  onOpenRun: (runId: string) => void;
}

export function Home({ active, list, refreshKey, onRefreshDone, onOpenRun }: Props) {
  const { runs, error, reload } = list;
  const [filter, setFilter] = useState<RunFilter>('all');

  useEffect(() => {
    if (!active) return;
    let cancelled = false;
    void reload().then((ok) => { if (!cancelled && refreshKey > 0) onRefreshDone(refreshKey, ok); });
    return () => { cancelled = true; };
  }, [active, refreshKey, onRefreshDone, reload]);

  const items = runs ?? [];
  // 所选那一类条数降到 0 时数字条那格不再可点，这里退回全部，免得列表空着取消不了。
  const overview = runsOverview(items);
  const shownFilter = overview.some((cell) => cell.filter === filter) ? filter : 'all';
  // 所选那一类清空后把筛选真正复位，之后再出现同类记录时不会自己筛回去。
  useEffect(() => {
    if (shownFilter !== filter) setFilter('all');
  }, [shownFilter, filter]);
  const shown = filterRuns(items, shownFilter);

  return (
    <div className="page">
      <div className="page-body home-body">
        {runs === null ? (
          <div className="home-empty">读取中…</div>
        ) : items.length === 0 ? (
          <div className="home-empty">
            <p>{homeEmptyText()}</p>
            {error !== '' && <p className="home-empty-error">{error}</p>}
          </div>
        ) : (
          <>
            <StatCards
              items={overview}
              activeFilter={shownFilter === 'all' ? null : shownFilter}
              onFilter={(next) => setFilter(next === 'done' || next === 'failed' ? next : 'all')}
            />
            <section className="card home-card">
              <table className="home-table">
                <thead>
                  <tr>
                    <th className="home-col-time">时间</th>
                    <th className="home-col-mode">模式</th>
                    <th>任务</th>
                    <th className="home-col-flow">进度</th>
                    <th className="home-col-status">状态</th>
                  </tr>
                </thead>
                <tbody>
                  {shown.map((item) => {
                    const tone = runStatusTone(item.status);
                    const cells = runRowCells(item);
                    const kind = modeKind('', item.presetName);
                    return (
                      <tr
                        key={item.runId}
                        tabIndex={0}
                        onClick={() => onOpenRun(item.runId)}
                        onKeyDown={(event) => {
                          if (event.key === 'Enter' || event.key === ' ') {
                            event.preventDefault();
                            onOpenRun(item.runId);
                          }
                        }}
                      >
                        <td className="home-col-time">{formatStartedAt(item.startedAt)}</td>
                        <td className="home-col-mode">
                          <span className={`home-mode tone-${kind}`} title={cells.mode}>
                            <Icon name={MODE_ICONS[kind]} size={14} />
                            <span className="home-mode-name">{cells.mode}</span>
                          </span>
                        </td>
                        <td className="home-col-task" title={cells.task}>{cells.task || '—'}</td>
                        <td className="home-col-flow">
                          <span className="home-flow">
                            {(item.nodes ?? []).map((node, index) => (
                              <span
                                key={index}
                                className={`home-flow-dot flow-${listNodeTone(node.status, item.status)}`}
                                title={`${node.role} · ${node.agent} · ${listNodeLabel(node.status, item.status)}`}
                              />
                            ))}
                          </span>
                        </td>
                        <td className="home-col-status">
                          <span className={`pill${tone === 'pill-alert' ? ' alert' : ''}`}>{runStatusLabel(item.status)}</span>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
              {shown.length === 0 && <p className="home-filter-empty">无记录</p>}
            </section>
          </>
        )}
      </div>
    </div>
  );
}
