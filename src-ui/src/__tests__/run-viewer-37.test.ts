import { describe, expect, it } from 'vitest';
import {
  acceptanceVerdict,
  acceptanceVerdictLabel,
  adoptAction,
  canAdopt,
  cardSubtitle,
  cardTitle,
  fallbackText,
  formatDuration,
  formatTokens,
  groupNodesByStage,
  identityMismatch,
  nodeStatusLabel,
  nodeStatusTone,
  pollIntervalMs,
  quotaResetText,
  reportedModelLabel,
  runElapsedMs,
  runStatusTone,
  runTaskTitle,
  flowStages,
  flowTone,
  nodeAnchorId,
  stageColumnCount,
  verdictTone,
  independenceTone,
} from '../viewer/run-view';
import type { RunView, RunViewNode } from '../tauri';

function node(overrides: Partial<RunViewNode> = {}): RunViewNode {
  return {
    nodeId: 'n1',
    stage: 1,
    role: '执行',
    agent: 'claude',
    provider: '',
    model: 'sonnet',
    status: 'done',
    errorKind: '',
    adopted: false,
    hasResult: true,
    text: '',
    skippedReason: '',
    modelReported: '',
    tokensIn: 1000,
    tokensOut: 200,
    tokensCache: 50,
    ms: 1500,
    fallbackFrom: '',
    fallbackTo: '',
    quotaResetsAt: '',
    swarmTitle: '',
    artifacts: null,
    independence: '',
    reviewStructured: false,
    reviewErrors: [],
    reviewSuggestions: [],
    ...overrides,
  };
}

function view(overrides: Partial<RunView> = {}): RunView {
  return {
    runId: 'run-1',
    graphId: 'g1',
    project: 'D:/p',
    presetName: '经济模式',
    graphTitle: '给解析器加测试',
    taskTitle: '',
    status: 'done',
    reason: '',
    startedAt: '2026-10-01T08:00:00.000Z',
    updatedAt: '2026-10-01T08:01:00.000Z',
    leftover: [],
    nodes: [],
    ...overrides,
  };
}

describe('run viewer data assembly (TASK-37)', () => {
  it('groups nodes by stage in summary order with role titles', () => {
    const nodes = [
      node({ nodeId: 'plan', stage: 1, role: '出方案' }),
      node({ nodeId: 'exec', stage: 2, role: '执行' }),
      node({ nodeId: 'accept', stage: 3, role: '验收' }),
      node({ nodeId: 'verify', stage: 3, role: '验证' }),
      // 修正轮补的执行与验收：深度与上一轮相同，归入同一阶段。
      node({ nodeId: 'exec-fix', stage: 2, role: '执行' }),
    ];
    const groups = groupNodesByStage({ nodes });
    expect(groups.map((group) => group.stage)).toEqual([1, 2, 3]);
    expect(groups.map((group) => group.title)).toEqual(['出方案', '执行', '验收']);
    // 组内保持 run 摘要顺序。
    expect(groups[1].nodes.map((n) => n.nodeId)).toEqual(['exec', 'exec-fix']);
    expect(groups[2].nodes.map((n) => n.nodeId)).toEqual(['accept', 'verify']);
    // 没有角色的阶段退回「第 N 阶段」。
    expect(groupNodesByStage({ nodes: [node({ role: '', stage: 4 })] })[0].title).toBe('第 4 阶段');
  });

  it('caps stage columns at 3', () => {
    expect(stageColumnCount(1)).toBe(1);
    expect(stageColumnCount(3)).toBe(3);
    expect(stageColumnCount(5)).toBe(3);
    expect(stageColumnCount(0)).toBe(1);
  });

  it('card titles show the role and swarm item; the task shows once in the page header', () => {
    expect(cardTitle(node({ role: '执行', swarmTitle: '改解析器' }))).toBe('执行 · 改解析器');
    expect(cardTitle(node({ role: '验收', swarmTitle: '' }))).toBe('验收');
    expect(cardTitle(node({ role: ' ', swarmTitle: '' }))).toBe('未命名角色');
    expect(runTaskTitle(view())).toBe('给解析器加测试');
    // 同项目的派发共用一张图：本次派发的原始需求优先于图标题。
    expect(runTaskTitle(view({ taskTitle: '阅读 calc.py' }))).toBe('阅读 calc.py');
    expect(runTaskTitle(view({ graphTitle: '' }))).toBe('');
    expect(verdictTone('PASS')).toBe('ok');
    expect(verdictTone('NEEDS_FIX')).toBe('alert');
    expect(verdictTone('UNKNOWN')).toBe('warn');
    expect(independenceTone('独立')).toBe('ok');
    expect(independenceTone('非独立：隔离不完整')).toBe('warn');
    expect(cardSubtitle(node({ agent: 'kimi', provider: 'kimi', model: 'k3' }))).toBe('Kimi Code/kimi/k3');
    expect(cardSubtitle(node({ agent: '', model: '' }))).toBe('未指定模型');
  });

  it('labels node statuses including skipped and error kinds', () => {
    expect(nodeStatusLabel(node({ status: 'done' }))).toBe('完成');
    expect(nodeStatusLabel(node({ status: 'pending' }))).toBe('运行中');
    expect(nodeStatusLabel(node({ status: 'draft' }))).toBe('未开始');
    expect(nodeStatusLabel(node({ status: 'quota_exhausted' }))).toBe('额度用尽');
    expect(nodeStatusLabel(node({ status: 'failed', errorKind: 'timeout' }))).toBe('超时');
    expect(nodeStatusLabel(node({ status: 'failed', errorKind: 'identity_mismatch' }))).toBe('实际模型不符');
    expect(nodeStatusLabel(node({ status: 'failed', errorKind: 'validation_failed' }))).toBe('验证命令未通过');
    expect(nodeStatusLabel(node({ status: 'failed', errorKind: 'cancelled' }))).toBe('已取消');
    expect(nodeStatusLabel(node({ status: 'failed', errorKind: 'error' }))).toBe('失败');
    expect(nodeStatusLabel(node({ status: 'done', skippedReason: '上游验证未通过' }))).toBe('已跳过');
    // 胶囊只给异常态；完成与待派用纯文字。
    expect(nodeStatusTone(node({ status: 'done' }))).toBe('plain');
    expect(nodeStatusTone(node({ status: 'draft' }))).toBe('plain');
    expect(nodeStatusTone(node({ status: 'running' as string }))).toBe('alert');
    expect(nodeStatusTone(node({ status: 'failed', errorKind: 'timeout' }))).toBe('alert');
  });

  it('reports identity without backfilling the requested model', () => {
    expect(reportedModelLabel(node({ modelReported: 'claude-sonnet-4-6' }))).toBe('claude-sonnet-4-6');
    // 运行中给「—」，不回填请求值。
    expect(reportedModelLabel(node({ status: 'pending' }))).toBe('—');
    // 终态拿不到真身：kimi 说明不报，其余标未报告。
    expect(reportedModelLabel(node({ agent: 'kimi' }))).toBe('未返回实际模型');
    expect(reportedModelLabel(node({ agent: 'claude' }))).toBe('未返回');
    // 切过备选时按备选的 agent 判断。
    expect(reportedModelLabel(node({ agent: 'claude', fallbackFrom: 'claude/sonnet', fallbackTo: 'kimi/k3' }))).toBe('未返回实际模型');
  });

  it('flags identity mismatch only when the engine judged it', () => {
    // R1-3：前端不做字符串比较，只在引擎判定的 errorKind 上标「真身不符」。
    expect(identityMismatch(node({ status: 'failed', errorKind: 'identity_mismatch' }))).toBe(true);
    expect(identityMismatch(node({ status: 'done', errorKind: '' }))).toBe(false);
    // 请求写别名、真身带 provider 前缀：正常结果不算不符。
    expect(identityMismatch(node({ model: 'sonnet', modelReported: 'claude-sonnet-4-6' }))).toBe(false);
    // 切过备选也不比备选模型名（模型名本身可含 /）。
    expect(identityMismatch(node({
      model: 'sonnet',
      modelReported: 'glm-5.3',
      fallbackFrom: 'claude/sonnet',
      fallbackTo: 'pi/glm-5.3',
    }))).toBe(false);
    // 没有真身同样不比。
    expect(identityMismatch(node({ modelReported: '', errorKind: '' }))).toBe(false);
  });

  it('shows quota reset time only for quota states', () => {
    expect(quotaResetText(node({
      status: 'quota_exhausted',
      quotaResetsAt: '2026-10-02T18:00:00Z',
    }))).toBe('恢复时间 2026-10-02T18:00:00Z');
    expect(quotaResetText(node({ status: 'quota_exhausted', quotaResetsAt: '' }))).toBe('');
    expect(quotaResetText(node({ status: 'done', quotaResetsAt: '2026-10-02T18:00:00Z' }))).toBe('');
  });

  it('formats fallback switch text', () => {
    expect(fallbackText(node({ fallbackFrom: 'claude/sonnet', fallbackTo: 'pi/glm' })))
      .toBe('已切备选：claude/sonnet → pi/glm');
    expect(fallbackText(node({}))).toBe('');
  });

  it('derives acceptance verdict for review roles only', () => {
    const accept = (text: string) => node({ role: '验收', text });
    expect(acceptanceVerdict(accept('结论：PASS'))).toBe('PASS');
    expect(acceptanceVerdict(accept('仍需修正：NEEDS_FIX'))).toBe('NEEDS_FIX');
    expect(acceptanceVerdict(accept('没给结论'))).toBe('UNKNOWN');
    // 未完成的验收按未判定。
    expect(acceptanceVerdict(node({ role: '验收', status: 'failed' }))).toBe('UNKNOWN');
    expect(acceptanceVerdict(node({ role: '验证', status: 'pending' }))).toBe('UNKNOWN');
    // 执行角色不显示结论。
    expect(acceptanceVerdict(node({ role: '执行', text: 'PASS' }))).toBeNull();
    // 分了两类时只看「会出错」有没有条目，模型自己写的结论词不算。
    expect(acceptanceVerdict(node({ role: '验收', text: 'PASS', reviewStructured: true, reviewErrors: ['越界。出错场景：空数组'] }))).toBe('NEEDS_FIX');
    expect(acceptanceVerdict(node({ role: '验收', text: 'NEEDS_FIX', reviewStructured: true, reviewSuggestions: ['命名'] }))).toBe('PASS');
    expect(acceptanceVerdictLabel('PASS')).toBe('通过');
    expect(acceptanceVerdictLabel('NEEDS_FIX')).toBe('需修正');
    expect(acceptanceVerdictLabel('UNKNOWN')).toBe('结论不明');
    expect(acceptanceVerdictLabel(null)).toBe('—');

    const noChanges = node({ status: 'no_changes', errorKind: 'no_changes' });
    expect(nodeStatusLabel(noChanges)).toBe('执行没有产物');
    expect(nodeStatusTone(noChanges)).toBe('alert');

    const unclear = node({ status: 'unclear', errorKind: 'unclear' });
    expect(nodeStatusLabel(unclear)).toBe('结论不明');
    expect(nodeStatusTone(unclear)).toBe('alert');
  });

  it('offers adopt only on nodes with settled results', () => {
    expect(canAdopt(node({ hasResult: true, status: 'done' }))).toBe(true);
    expect(canAdopt(node({ hasResult: true, status: 'failed' }))).toBe(true);
    expect(canAdopt(node({ hasResult: true, status: 'quota_exhausted' }))).toBe(true);
    expect(canAdopt(node({ hasResult: true, status: 'pending' }))).toBe(false);
    expect(canAdopt(node({ hasResult: true, status: 'draft' }))).toBe(false);
    expect(canAdopt(node({ hasResult: false, status: 'done' }))).toBe(false);
  });

  it('adopt action has no cancel: adopted cards show a settled label and are not clickable', () => {
    // R1-2：引擎 adopt 只写采纳标记，第一版不做取消。
    expect(adoptAction(node({ hasResult: true, status: 'done', adopted: false })))
      .toEqual({ label: '采纳', clickable: true });
    expect(adoptAction(node({ hasResult: true, status: 'quota_exhausted', adopted: true })))
      .toEqual({ label: '已采纳', clickable: false });
    // 没有结果或未落定：没有采纳动作。
    expect(adoptAction(node({ hasResult: false, status: 'done' }))).toBeNull();
    expect(adoptAction(node({ hasResult: true, status: 'pending' }))).toBeNull();
  });

  it('tones run statuses: pills for running and failures, plain text for done', () => {
    // R1-11：运行中、失败、已拒绝用胶囊，已完成用纯文字。
    expect(runStatusTone('running')).toBe('pill');
    expect(runStatusTone('failed')).toBe('pill-alert');
    expect(runStatusTone('rejected')).toBe('pill-alert');
    expect(runStatusTone('done')).toBe('plain');
  });

  it('stops polling once the run reaches a terminal state', () => {
    expect(pollIntervalMs('running')).toBe(2000);
    expect(pollIntervalMs('done')).toBeNull();
    expect(pollIntervalMs('failed')).toBeNull();
    expect(pollIntervalMs('rejected')).toBeNull();
  });

  it('computes elapsed time from started_at to updatedAt for terminal runs', () => {
    const base = view({ startedAt: '2026-10-01T08:00:00.000Z', updatedAt: '2026-10-01T08:01:00.000Z' });
    expect(runElapsedMs(base, Date.parse('2026-10-01T09:00:00.000Z'))).toBe(60_000);
    // 运行中按当前时刻。
    expect(runElapsedMs(view({ ...base, status: 'running' }), Date.parse('2026-10-01T08:00:30.000Z'))).toBe(30_000);
    // 时间解析不出来给 null。
    expect(runElapsedMs(view({ startedAt: '不是时间' }), 0)).toBeNull();
  });

  it('formats durations and token numbers', () => {
    expect(formatDuration(1500)).toBe('1.5 秒');
    expect(formatDuration(null)).toBe('—');
    expect(formatTokens(null)).toBe('—');
    expect(formatTokens(0)).toBe('—');
    expect(formatTokens(9500)).toBe('9500');
    expect(formatTokens(95000)).toBe('95k');
    expect(formatTokens(1_234_567)).toBe('1.2m');
  });
});

describe('派发流程图（TASK-98）', () => {
  it('状态色：未开始、运行中、完成、需修正、失败；跳过的算未开始', () => {
    expect(flowTone(node({ status: 'draft' }))).toBe('idle');
    expect(flowTone(node({ status: 'pending' }))).toBe('running');
    // 整次派发已结束、这一路还停在运行中：已中断。
    expect(flowTone(node({ status: 'pending' }), 'failed')).toBe('fail');
    expect(flowTone(node({ status: 'done' }))).toBe('done');
    expect(flowTone(node({ status: 'done', role: '验收', reviewStructured: true, reviewErrors: ['x'] }))).toBe('fix');
    expect(flowTone(node({ status: 'done', role: '验证', reviewStructured: true, reviewErrors: [] }))).toBe('done');
    expect(flowTone(node({ status: 'failed', errorKind: 'timeout' }))).toBe('fail');
    expect(flowTone(node({ status: 'quota_exhausted' }))).toBe('fail');
    expect(flowTone(node({ status: 'done', skippedReason: '上游失败' }))).toBe('idle');
  });

  it('按引擎给的轮次分行：验证重试与原执行同层级也分到下一轮，同角色连续阶段不算新一轮', () => {
    const stages = flowStages({
      nodes: [
        node({ nodeId: 'p', stage: 1, round: 1, role: '出方案' }),
        node({ nodeId: 'e1', stage: 2, round: 1, role: '执行' }),
        node({ nodeId: 'a1', stage: 3, round: 1, role: '验收' }),
        // 验证命令失败后的重试：与 e1 同层级，引擎算作第 2 轮。
        node({ nodeId: 'e2', stage: 2, round: 2, role: '执行' }),
        node({ nodeId: 'a2', stage: 3, round: 2, role: '验收' }),
        // 自定义模式里先后两个验证阶段：同一轮。
        node({ nodeId: 'v1', stage: 4, round: 2, role: '验证' }),
        node({ nodeId: 'v2', stage: 5, round: 2, role: '验证' }),
      ],
    });
    expect(stages.map((s) => [s.title, s.round, s.startsRound, s.nodes.map((n) => n.nodeId)])).toEqual([
      ['出方案', 1, false, ['p']],
      ['执行', 1, false, ['e1']],
      ['验收', 1, false, ['a1']],
      ['执行', 2, true, ['e2']],
      ['验收', 2, false, ['a2']],
      ['验证', 2, false, ['v1']],
      ['验证', 2, false, ['v2']],
    ]);
    // 旧版引擎没有 round：全部按第 1 轮。
    expect(flowStages({ nodes: [node({ nodeId: 'x', stage: 1 }), node({ nodeId: 'y', stage: 2 })] })
      .map((s) => s.round)).toEqual([1, 1]);
    expect(flowStages({ nodes: [] })).toEqual([]);
    expect(nodeAnchorId('abc')).toBe('run-node-abc');
  });
});
