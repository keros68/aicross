// StartPage.tsx — 「开始」页：上面一张就绪卡（探测、选主 agent、skill 与命令行状态、一键配好），
// 下面审与干活两张卡并排，卡里直接换模式、换人、调思考强度与审查家数，底部是回到主 agent 里的
// 示例输入；再下面是最近三条协作记录。一键配好依次：装或升级 skill、写入短命令、macOS 接入
// 命令行、一键推荐（不动手选人选）。数据取 config_snapshot(host)、skill_status、slash_list、
// cli_link_status；同一时间只跑一个写入。

import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  commands,
  isTauri,
  type CliLinkStatus,
  type ConfigSnapshot,
  type DetectProgress,
  type HostEntry,
  type ModeEntry,
  type RunListItem,
  type SkillStatus,
  type SlashList,
} from '../tauri';
import { flowColumns, needsFirstDetect, seatOptions, type SeatOption } from './config-view';
import { canUpgradeHere, findHostStatus, managerText, outdatedText, recommendNotes, staleExternal } from './skill-view';
import {
  cardExample,
  invokeText,
  needsSkillInstall,
  reviewChoices,
  reviewMode,
  setupHint,
  setupState,
  workChoices,
  workMode,
  workerAgents,
} from './start-view';
import { MODE_ICONS, modeGuide, modeKind } from './mode-kind';
import { canDecrease, canIncrease, decreaseConfirmText, seatsLostOnDecrease } from './mode-count';
import { SeatRow } from './SeatRow';
import { CopyButton } from './SlashCard';
import { formatStartedAt, runRowCells } from '../viewer/run-list';
import { runStatusLabel, runStatusTone } from '../viewer/run-view';
import { Icon } from '../components/common/Icon';
import { ConfirmDialog } from '../components/common/ConfirmDialog';
import './ConfigPages.css';

type Busy = 'detect' | 'setup' | 'upgrade' | 'cli' | 'mode' | null;

export function StartPage({
  active,
  host,
  hosts,
  onSelectHost,
  refreshKey,
  onRefreshDone,
  onDetected,
  onGoModes,
  onGoResources,
  runs,
  onGoRuns,
  onOpenRun,
}: {
  active: boolean;
  host: HostEntry | null;
  hosts: HostEntry[] | null;
  onSelectHost: (id: string) => void;
  refreshKey: number;
  onRefreshDone: (key: number, ok: boolean) => void;
  /** 探测完成后通知外壳重读主 agent 列表。 */
  onDetected: () => Promise<boolean> | void;
  onGoModes: () => void;
  onGoResources: () => void;
  /** 外壳读到的协作记录（null 为还没读到）。 */
  runs: RunListItem[] | null;
  onGoRuns: () => void;
  onOpenRun: (runId: string) => void;
}) {
  const hostId = host?.id ?? '';
  const [snapshot, setSnapshot] = useState<ConfigSnapshot | null>(null);
  const [skill, setSkill] = useState<SkillStatus | null>(null);
  const [slash, setSlash] = useState<SlashList | null>(null);
  const [cli, setCli] = useState<CliLinkStatus | null>(null);
  const [error, setError] = useState('');
  const [notes, setNotes] = useState<string[]>([]);
  /** 一键配好这次做了什么（写入的短命令、接入的命令行），逐条显示。 */
  const [setupDone, setSetupDone] = useState<string[]>([]);
  const [upgradeNote, setUpgradeNote] = useState('');
  /** 替换别人装的旧版前先确认；'setup' 表示确认后接着一键配好。 */
  const [confirm, setConfirm] = useState<'upgrade' | 'setup' | null>(null);
  const [countAsk, setCountAsk] = useState<{ mode: ModeEntry; next: number; text: string } | null>(null);
  const closeCount = useCallback(() => setCountAsk(null), []);
  const [progress, setProgress] = useState<{ done: number; total: number } | null>(null);
  const [seatBusy, setSeatBusy] = useState(false);
  const [busy, setBusyState] = useState<Busy>(null);
  const busyRef = useRef<Busy>(null);
  const setBusy = (next: Busy) => {
    busyRef.current = next;
    setBusyState(next);
  };

  /** 读四份数据；任一失败只记错误，已有数据保留。返回是否全部读到。 */
  const load = useCallback(async (): Promise<boolean> => {
    const results = await Promise.allSettled([
      commands.configSnapshot(hostId === '' ? null : hostId).then(setSnapshot),
      commands.skillStatus().then(setSkill),
      hostId === '' ? Promise.resolve() : commands.slashList(hostId).then(setSlash),
      commands.cliLinkStatus().then(setCli),
    ]);
    const failed = results.find((result): result is PromiseRejectedResult => result.status === 'rejected');
    setError(failed ? String(failed.reason) : '');
    return failed === undefined;
  }, [hostId]);

  useEffect(() => {
    if (!active) return;
    if (!isTauri || busyRef.current !== null) {
      if (refreshKey > 0) onRefreshDone(refreshKey, true);
      return;
    }
    let cancelled = false;
    void load().then((ok) => {
      if (!cancelled && refreshKey > 0) onRefreshDone(refreshKey, ok);
    });
    return () => { cancelled = true; };
  }, [active, load, refreshKey, onRefreshDone]);

  const options = useMemo(() => seatOptions(snapshot?.resources), [snapshot]);

  if (!isTauri) {
    return (
      <div className="page">
        <div className="page-body"><p className="cfg-empty">仅在 aicross 窗口中可用</p></div>
      </div>
    );
  }

  const resources = snapshot?.resources ?? null;
  const detected = resources !== null && !needsFirstDetect(resources);
  const workers = workerAgents(resources, hostId);
  const bundled = skill?.bundledVersion ?? '';
  const skillHost = findHostStatus(skill, hostId);
  const modes = snapshot?.config.modes ?? [];
  const defaultMode = snapshot?.config.defaultMode ?? '';
  const reviewId = snapshot?.config.reviewMode;
  const state = setupState({
    detected,
    host: hostId,
    skillHost,
    skillLoaded: skill !== null,
    bundledVersion: bundled,
    modes,
    defaultMode,
    reviewMode: reviewId,
  });
  const external = skillHost?.locations.find((location) => location.kind === 'external' && location.readByThisHost !== false) ?? null;
  const stale = staleExternal(skillHost);
  const upgradable = stale !== null && canUpgradeHere(stale);
  const command = invokeText(hostId, slash?.invoke);
  const review = reviewMode(modes, defaultMode, reviewId);
  const work = workMode(modes, defaultMode);
  const hint = setupHint([review, work], notes);
  const hostName = host?.name || hostId;
  const usableModels = workers.reduce((sum, worker) => sum + worker.models, 0);
  const families = new Set(workers.flatMap((worker) => worker.families));
  const locked = busy !== null || seatBusy;

  const detect = async () => {
    if (busyRef.current !== null) return;
    setBusy('detect');
    setError('');
    setProgress(null);
    let unlisten: (() => void) | undefined;
    try {
      const { listen } = await import('@tauri-apps/api/event');
      unlisten = await listen<DetectProgress>('resources-detect-progress', (event) => {
        setProgress({ done: event.payload.done, total: event.payload.total });
      });
    } catch { /* 事件不可用 */ }
    let failure = '';
    try {
      await commands.resourcesDetect();
    } catch (err) {
      failure = String(err);
    }
    unlisten?.();
    await onDetected();
    await load();
    if (failure !== '') setError(failure);
    setProgress(null);
    setBusy(null);
  };

  /** 升级 skill：别人装的旧版换成内置版（原文件备份），我们装的旧版就地更新。 */
  const upgradeSkill = async (): Promise<void> => {
    if (stale !== null) {
      const result = await commands.skillUpgrade(hostId, stale.path) as { notes?: string[] };
      setUpgradeNote((result.notes ?? []).join('；'));
    } else {
      await commands.skillInstall(hostId, 'global');
    }
  };

  const runUpgrade = async () => {
    if (busyRef.current !== null || hostId === '') return;
    setBusy('upgrade');
    setError('');
    let failure = '';
    try {
      await upgradeSkill();
    } catch (err) {
      failure = String(err);
    }
    await load();
    if (failure !== '') setError(failure);
    setBusy(null);
  };

  /** 短命令与命令行写不进去不拦一键推荐，原因写进这次的结果里。 */
  const writeExtras = async (): Promise<string[]> => {
    const lines: string[] = [];
    if (slash?.supported !== false) {
      try {
        const result = await commands.slashAddAll(hostId, null);
        if ((result.added ?? []).length > 0) lines.push(`已写入短命令：${(result.added ?? []).join('、')}`);
        const taken = (result.skipped ?? []).length;
        if (taken > 0) lines.push(`${taken} 个短命令未写入，可在 skill 页查看原因`);
      } catch (err) {
        lines.push(`短命令未写入：${String(err)}`);
      }
    }
    if (cli?.needed && cli.linked === null) {
      try {
        const next = await commands.cliLinkInstall();
        setCli(next);
        lines.push(next.onPath
          ? `已接入命令行：${next.target}`
          : `已接入命令行：${next.target}；该目录不在 PATH 上，终端里要写完整路径`);
      } catch (err) {
        lines.push(`命令行未接入：${String(err)}`);
      }
    }
    return lines;
  };

  const runSetup = async () => {
    if (busyRef.current !== null || hostId === '') return;
    setBusy('setup');
    setError('');
    setNotes([]);
    setSetupDone([]);
    let failure = '';
    try {
      if (upgradable) await upgradeSkill();
      else if (needsSkillInstall(skillHost, bundled)) await commands.skillInstall(hostId, 'global');
      const done = await writeExtras();
      const result = await commands.configRecommend(hostId, null, false);
      setNotes(recommendNotes(result.notes));
      setSetupDone(done);
    } catch (err) {
      failure = String(err);
    }
    await load();
    if (failure !== '') setError(failure);
    setBusy(null);
  };

  const linkCli = async () => {
    if (busyRef.current !== null) return;
    setBusy('cli');
    setError('');
    try {
      setCli(await commands.cliLinkInstall());
    } catch (err) {
      setError(String(err));
    }
    setBusy(null);
  };

  /** 换审或干活用的模式；干活写默认模式，审写审用的模式。 */
  const chooseMode = async (kind: 'review' | 'work', id: string) => {
    if (busyRef.current !== null || hostId === '') return;
    setBusy('mode');
    setError('');
    try {
      if (kind === 'review') await commands.configSetReviewMode(hostId, id);
      else await commands.configSetDefaultMode(hostId, id);
    } catch (err) {
      setError(String(err));
    }
    await load();
    setBusy(null);
  };

  const applyCount = async (mode: ModeEntry, next: number) => {
    setCountAsk(null);
    if (busyRef.current !== null) return;
    setBusy('mode');
    setError('');
    try {
      await commands.configSetCount(hostId, mode.id, next);
    } catch (err) {
      setError(String(err));
    }
    await load();
    setBusy(null);
  };

  /** 减少时末尾位置有本模式人选就先确认，与模式页一致。 */
  const changeCount = (mode: ModeEntry, delta: 1 | -1) => {
    const count = mode.count;
    if (!count) return;
    const next = count.value + delta;
    if (delta < 0) {
      const lost = seatsLostOnDecrease(mode, count.role, next);
      if (lost > 0) {
        setCountAsk({ mode, next, text: decreaseConfirmText(count.role, next, lost) });
        return;
      }
    }
    void applyCount(mode, next);
  };

  /** 卡里换人：写入后整页重读（审与干活可能是同一模式）。 */
  const submitSeat = async (action: () => Promise<ModeEntry>) => {
    await action();
    await load();
  };

  const setup = () => {
    if (upgradable) setConfirm('setup');
    else void runSetup();
  };

  const upgrade = () => {
    if (upgradable) setConfirm('upgrade');
    else void runUpgrade();
  };

  const detectLabel = busy === 'detect'
    ? progress && progress.total > 0 ? `探测中 ${progress.done}/${progress.total}` : '探测中…'
    : detected ? '重新探测' : '探测';

  const heroTitle = !detected
    ? '探测本机的 agent 与模型'
    : hostId === ''
      ? '没有找到可用的主 agent'
      : state === 'done' ? `${hostName} 已配好` : `为 ${hostName} 配好审与干活`;
  const heroSub = !detected
    ? '一次探测同时找出主 agent 与副 agent，只读取，不改配置'
    : hostId === ''
      ? '装好并登录 Claude Code、Codex、Kimi Code 等任一软件后重新探测'
      : state === 'done'
        ? `在下方换人后立即生效；回到 ${hostName} 输入示例即可开始`
        : '一键配好：装 ai-cross skill、写入短命令、按推荐补齐人选；手选的人选不改动';

  const recent = (runs ?? []).slice(0, 3);

  return (
    <div className="page">
      <div className="page-body start-body">
        {error !== '' && <p className="cfg-error cfg-head-error">{error}</p>}

        <section className={`card start-hero${state === 'done' ? ' done' : ''}`}>
          <div className="card-row card-head">
            <span className={`icon-block start-hero-icon${state === 'done' ? ' done' : ''}`}>
              <Icon name={state === 'done' ? 'check' : 'sparkles'} size={20} />
            </span>
            <div className="start-head-text">
              <div className="start-hero-title">{heroTitle}</div>
              <div className="card-sub">{heroSub}</div>
            </div>
            <button
              type="button"
              className={`btn${detected ? '' : ' primary'}`}
              disabled={busy !== null}
              title="一次探测同时找出主 agent 与副 agent"
              onClick={() => void detect()}
            >
              <Icon name={detected ? 'refresh' : 'search'} />
              {detectLabel}
            </button>
            {(state === 'todo' || state === 'done') && (
              <button
                type="button"
                className={`btn${state === 'done' ? '' : ' primary'}`}
                disabled={busy !== null || skill === null}
                onClick={setup}
              >
                <Icon name="sparkles" />
                {busy === 'setup' ? '配置中…' : state === 'done' ? '重新推荐' : '一键配好'}
              </button>
            )}
          </div>
          {detected && hosts !== null && hosts.length > 1 && (
            <div className="card-row start-host-row">
              <span className="start-label">主 agent</span>
              <div className="segmented start-hosts">
                {hosts.map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    className={`segmented-item${item.id === hostId ? ' selected' : ''}`}
                    aria-pressed={item.id === hostId}
                    disabled={busy !== null}
                    onClick={() => onSelectHost(item.id)}
                  >
                    {item.name}
                  </button>
                ))}
              </div>
            </div>
          )}
          {detected && hostId !== '' && (
            <div className="card-row start-status-row">
              {skill !== null && (
                <span className="start-status">
                  <span className="start-status-label">ai-cross skill</span>
                  <SkillState
                    skillHost={skillHost}
                    external={external}
                    bundled={bundled}
                    busy={busy !== null}
                    upgrading={busy === 'upgrade'}
                    onUpgrade={upgrade}
                  />
                </span>
              )}
              <span className="start-status">
                <span className="start-status-label">副 agent</span>
                <button type="button" className="pill start-status-link" title="查看本机模型" onClick={onGoResources}>
                  {workers.length} 个 · 可用模型 {usableModels} 个{families.size > 1 ? ` · ${families.size} 家` : ''}
                </button>
              </span>
              {cli?.needed && (
                <span className="start-status">
                  <span className="start-status-label">命令行</span>
                  {cli.linked !== null ? (
                    <span className="pill ok" title={cli.linked}>已接入</span>
                  ) : (
                    <>
                      <span className="pill warn">未接入</span>
                      <button type="button" className="btn small" disabled={busy !== null} title={`链接到 ${cli.target}`} onClick={() => void linkCli()}>
                        {busy === 'cli' ? '接入中…' : '接入'}
                      </button>
                    </>
                  )}
                </span>
              )}
            </div>
          )}
          {(upgradeNote !== '' || setupDone.length > 0) && (
            <div className="card-row start-notes">
              {upgradeNote !== '' && <div className="card-sub start-note">{upgradeNote}</div>}
              {setupDone.map((line) => <div key={line} className="card-sub start-note">{line}</div>)}
            </div>
          )}
          {detected && hostId !== '' && hint.missing > 0 && (
            <div className="card-row start-notes">
              <div className="start-note">
                还有 {hint.missing} 个位置没选到人。
                {hint.reasons.length > 0 ? `${hint.reasons.join('；')}。` : '点「一键配好」按推荐补上，或在下方手选。'}
                {hint.unverified > 0 && `本机模型页还有 ${hint.unverified} 个模型没验证，验证通过后再点「重新推荐」。`}
              </div>
              {hint.unverified > 0 && (
                <div className="start-note-actions">
                  <button type="button" className="btn" onClick={onGoResources}>去验证</button>
                </div>
              )}
            </div>
          )}
        </section>

        {detected && hostId !== '' && snapshot !== null && (
          <div className="start-cards">
            {(['review', 'work'] as const).map((kind) => {
              const mode = kind === 'review' ? review : work;
              const choices = kind === 'review' ? reviewChoices(modes) : workChoices(modes);
              return (
                <ModeCard
                  key={kind}
                  title={kind === 'review' ? '审' : '干活'}
                  mode={mode}
                  choices={choices}
                  hostId={hostId}
                  options={options}
                  locked={locked}
                  example={mode ? cardExample(kind, mode.id, command, slash?.modes) : ''}
                  onChoose={(id) => void chooseMode(kind, id)}
                  onCount={changeCount}
                  submit={submitSeat}
                  onBusyChange={setSeatBusy}
                  onGoModes={onGoModes}
                />
              );
            })}
          </div>
        )}

        {recent.length > 0 && (
          <section className="card start-recent">
            <div className="card-row card-head">
              <div className="start-head-text"><div className="card-title">最近记录</div></div>
              <button type="button" className="btn small" onClick={onGoRuns}>全部</button>
            </div>
            {recent.map((item) => {
              const kind = modeKind('', item.presetName);
              const cells = runRowCells(item);
              return (
                <button key={item.runId} type="button" className="card-row start-recent-row" onClick={() => onOpenRun(item.runId)}>
                  <span className={`home-mode tone-${kind}`} title={cells.mode}>
                    <Icon name={MODE_ICONS[kind]} size={14} />
                    <span className="home-mode-name">{cells.mode}</span>
                  </span>
                  <span className="start-recent-task" title={cells.task}>{cells.task || '—'}</span>
                  <span className="start-recent-time">{formatStartedAt(item.startedAt)}</span>
                  <span className={`pill${runStatusTone(item.status) === 'pill-alert' ? ' alert' : runStatusTone(item.status) === 'plain' ? ' muted' : ''}`}>
                    {runStatusLabel(item.status)}
                  </span>
                </button>
              );
            })}
          </section>
        )}

        {confirm !== null && stale !== null && (
          <ConfirmDialog
            title="升级 ai-cross skill"
            confirmLabel="升级"
            onCancel={() => setConfirm(null)}
            onConfirm={() => {
              const next = confirm;
              setConfirm(null);
              void (next === 'setup' ? runSetup() : runUpgrade());
            }}
          >
            {host?.name ?? hostId} 里的 ai-cross skill 是 {stale.version || '旧版'}，由其他软件安装，读不到 aicross
            的设置。升级会换成 {bundled}，原来的文件备份到同一配置目录下的 .aicross-skill-backup，之后随 aicross 更新。
          </ConfirmDialog>
        )}
        {countAsk && (
          <ConfirmDialog
            title={countAsk.text}
            confirmLabel="减少"
            onConfirm={() => void applyCount(countAsk.mode, countAsk.next)}
            onCancel={closeCount}
          />
        )}
      </div>
    </div>
  );
}

/** 审或干活一张卡：模式下拉、审查家数、各位置换人，底部示例输入。 */
function ModeCard({
  title,
  mode,
  choices,
  hostId,
  options,
  locked,
  example,
  onChoose,
  onCount,
  submit,
  onBusyChange,
  onGoModes,
}: {
  title: string;
  mode: ModeEntry | null;
  choices: ModeEntry[];
  hostId: string;
  options: SeatOption[];
  locked: boolean;
  example: string;
  onChoose: (id: string) => void;
  onCount: (mode: ModeEntry, delta: 1 | -1) => void;
  submit: (action: () => Promise<ModeEntry>) => Promise<void>;
  onBusyChange: (busy: boolean) => void;
  onGoModes: () => void;
}) {
  if (mode === null) {
    return (
      <section className="card start-card">
        <div className="card-row card-head"><div className="card-title">{title}</div></div>
        <div className="card-row card-note">未找到模式，到模式页查看</div>
      </section>
    );
  }
  const kind = mode.builtin ? modeKind(mode.id, mode.name) : 'custom';
  const guide = modeGuide(mode);
  const seats = flowColumns(mode.stages).flatMap((column) => column.seats);
  const listed = choices.some((choice) => choice.id === mode.id) ? choices : [mode, ...choices];
  return (
    <section className={`card start-card tone-${kind}`}>
      <div className="card-row card-head">
        <span className={`icon-block toned tone-${kind}`}>
          <Icon name={MODE_ICONS[kind]} size={18} />
        </span>
        <div className="start-head-text">
          <div className="start-card-title-line">
            <span className="card-title">{title}</span>
            <select
              className="pill-select start-mode-select"
              aria-label={`${title}用的模式`}
              value={mode.id}
              disabled={locked}
              onChange={(event) => onChoose(event.target.value)}
            >
              {listed.map((choice) => <option key={choice.id} value={choice.id}>{choice.name}</option>)}
            </select>
          </div>
          {guide.text !== '' && <div className="card-sub start-card-guide" title={guide.hint || undefined}>{guide.text}</div>}
        </div>
        {mode.count && (
          <span className="count-stepper">
            <span className="count-label">{mode.count.role} × {mode.count.value}</span>
            <button
              type="button"
              className="icon-btn count-btn"
              title="减少"
              aria-label={`减少${mode.count.role}`}
              disabled={locked || !canDecrease(mode.count)}
              onClick={() => onCount(mode, -1)}
            >
              <Icon name="minus" size={14} />
            </button>
            <button
              type="button"
              className="icon-btn count-btn"
              title="增加"
              aria-label={`增加${mode.count.role}`}
              disabled={locked || !canIncrease(mode.count)}
              onClick={() => onCount(mode, 1)}
            >
              <Icon name="plus" size={14} />
            </button>
          </span>
        )}
      </div>
      {seats.length === 0 && <div className="card-row card-note">无位置</div>}
      {seats.map((item) => (
        <SeatRow
          key={`${mode.id}:${item.stage}:${item.index}:${JSON.stringify(item.node.seat)}`}
          host={hostId}
          mode={mode}
          stage={item.stage}
          index={item.index}
          node={item.node}
          options={options}
          locked={locked}
          submit={submit}
          onBusyChange={onBusyChange}
          compact
        />
      ))}
      <div className="start-card-spacer" />
      <div className="card-row start-card-foot">
        <code className="cfg-mono start-example-text" title={example}>{example}</code>
        <CopyButton text={example} icon />
        <button type="button" className="icon-btn" title="在模式页设置备选与写入方式" aria-label="在模式页设置" onClick={onGoModes}>
          <Icon name="sliders" />
        </button>
      </div>
    </section>
  );
}

function SkillState({
  skillHost,
  external,
  bundled,
  busy,
  upgrading,
  onUpgrade,
}: {
  skillHost: ReturnType<typeof findHostStatus>;
  external: NonNullable<ReturnType<typeof findHostStatus>>['locations'][number] | null;
  bundled: string;
  busy: boolean;
  upgrading: boolean;
  onUpgrade: () => void;
}) {
  const upgradeButton = (
    <button type="button" className="btn primary" disabled={busy} onClick={onUpgrade}>
      {upgrading ? '升级中…' : '升级'}
    </button>
  );
  if (external) {
    const old = outdatedText(external, bundled);
    return (
      <>
        <span className="pill">{managerText(external.manager)}{external.version ? ` · ${external.version}` : ''}</span>
        {old !== '' && <span className="pill warn">{old}</span>}
        {old !== '' && (canUpgradeHere(external) ? upgradeButton : <span className="card-sub">在 skills-manager 里更新</span>)}
      </>
    );
  }
  const ours = skillHost?.locations.find((location) => location.kind === 'ours' && location.readByThisHost !== false);
  if (!ours) return <span className="pill muted">未安装</span>;
  if (bundled !== '' && ours.version.trim() !== bundled) {
    return (
      <>
        <span className="pill warn">需要升级 · {ours.version} → {bundled}</span>
        {upgradeButton}
      </>
    );
  }
  return <span className="pill ok">已安装{ours.version ? ` · ${ours.version}` : ''}</span>;
}
