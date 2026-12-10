// RunFlow.tsx — 查看页页头下的派发流程图（TASK-98）：按阶段从左到右排节点，节点颜色表示
// 状态，每个修正轮另起一行、行首标轮次；点节点滚到下方对应的结果卡。只有运行中的节点
// 边框有轻微明暗变化（系统设了减少动态效果时不动）。

import { Fragment } from 'react';
import type { RunView } from '../tauri';
import { AgentIcon } from '../components/common/AgentIcon';
import { Icon } from '../components/common/Icon';
import { cardSubtitle, cardTitle, flowInterrupted, flowStages, flowTone, nodeAnchorId, nodeStatusLabel } from './run-view';

export function RunFlow({ view }: { view: Pick<RunView, 'nodes' | 'status'> }) {
  const stages = flowStages(view);
  if (stages.length === 0) return null;
  // 有修正轮时第一行也标「第 1 轮」，各行对齐。
  const rounds = stages.some((stage) => stage.startsRound);
  // 滚到结果卡并把焦点移过去，键盘用户接着按 Tab 从卡片往下走。
  const jump = (nodeId: string) => {
    const card = document.getElementById(nodeAnchorId(nodeId));
    card?.scrollIntoView({ behavior: 'smooth', block: 'start' });
    card?.focus({ preventScroll: true });
  };
  return (
    <div className="run-flow" aria-label="派发流程">
      {stages.map((stage, index) => (
        <Fragment key={`${stage.round}:${stage.stage}`}>
          {stage.startsRound && <span className="run-flow-break" aria-hidden="true" />}
          {stage.startsRound || (index === 0 && rounds) ? (
            <span className="run-flow-round">
              <Icon name="refresh" size={12} />
              第 {stage.round} 轮
            </span>
          ) : index > 0 && <span className="run-flow-link" aria-hidden="true" />}
          <div className="run-flow-stage">
            {stage.nodes.map((node) => {
              const tone = flowTone(node, view.status);
              const label = flowInterrupted(node, view.status) ? '已中断' : tone === 'fix' ? '需修正' : nodeStatusLabel(node);
              return (
                <button
                  key={node.nodeId}
                  type="button"
                  className={`run-flow-node flow-${tone}`}
                  title={`${cardTitle(node)} · ${cardSubtitle(node)} · ${label}`}
                  onClick={() => jump(node.nodeId)}
                >
                  <span className="run-flow-dot" aria-hidden="true" />
                  <AgentIcon agent={node.agent} size={14} />
                  <span className="run-flow-text">
                    <span className="run-flow-role">{cardTitle(node)}</span>
                    <span className="run-flow-model">{cardSubtitle(node)}</span>
                  </span>
                  <span className="run-flow-state">{label}</span>
                </button>
              );
            })}
          </div>
        </Fragment>
      ))}
    </div>
  );
}
