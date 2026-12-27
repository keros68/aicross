// SeatRow.tsx — 模式里一个位置的一行：左边「阶段号 · 角色」，右边模型、思考、备选，选完即保存
// （config_set_seat，Rust 侧记为手选）。模式页与开始页的审 / 干活卡共用；compact 时只留模型与思考。

import { useEffect, useRef, useState } from 'react';
import { commands, type ModeEntry, type ModeSeatNode } from '../tauri';
import {
  THINKING_OPTIONS,
  optionsWithCurrent,
  seatDraft,
  seatFromDraft,
  seatRowState,
  type SeatDraft,
  type SeatOption,
} from './config-view';
import { ModelPicker } from './ModelPicker';
import { levelChoices, mergeLevels } from './model-level';
import { seatRoleText } from './newuser-view';
import { FOCUS_CUSTOM, FOCUS_MAX, focusChoices, focusError, focusIndex } from './focus-view';

const CLEAR_KEY = '\u0000clear';

/** 评审视角：下拉选可选视角或「默认」，「自定义…」进入行内输入框（回车保存、Esc 取消）。 */
function FocusSelect({
  options,
  current,
  disabled,
  onSave,
}: {
  options: string[];
  current: string;
  disabled: boolean;
  onSave: (focus: string) => void;
}) {
  const [custom, setCustom] = useState<string | null>(null);
  if (custom !== null) {
    const error = focusError(custom);
    const submit = () => {
      if (error !== '') return;
      onSave(custom.trim());
      setCustom(null);
    };
    return (
      <span className="focus-custom">
        <input
          className="focus-input"
          value={custom}
          maxLength={FOCUS_MAX + 10}
          autoFocus
          aria-label="自定义视角"
          aria-invalid={custom !== '' && error !== ''}
          onChange={(event) => setCustom(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
              event.preventDefault();
              submit();
            } else if (event.key === 'Escape') {
              event.preventDefault();
              event.stopPropagation();
              setCustom(null);
            }
          }}
          onBlur={() => setCustom(null)}
        />
        {custom !== '' && error !== '' && <span className="cfg-error">{error}</span>}
      </span>
    );
  }
  return (
    <select
      className="pill-select focus-select"
      aria-label="视角"
      value={current}
      disabled={disabled}
      onChange={(event) => {
        const value = event.target.value;
        if (value === FOCUS_CUSTOM) setCustom('');
        else onSave(value);
      }}
    >
      {focusChoices(options, current).map((choice) => (
        <option key={choice.value} value={choice.value}>{choice.label}</option>
      ))}
    </select>
  );
}

/** 一个位置一行：左边「阶段号 · 角色」，右边模型选择、思考、备选，选完即保存。 */
export function SeatRow({
  host,
  mode,
  stage,
  index,
  node,
  options,
  locked,
  submit,
  onBusyChange,
  compact = false,
}: {
  host: string;
  mode: ModeEntry;
  stage: number;
  index: number;
  node: ModeSeatNode;
  options: SeatOption[];
  /** 其他位置在保存或一键推荐进行中。 */
  locked: boolean;
  /** 发出保存或清除并把结果并入页面快照；失败时抛出 stderr 那行说明。 */
  submit: (action: () => Promise<ModeEntry>) => Promise<void>;
  onBusyChange: (busy: boolean) => void;
  /** 开始页卡片里用：不显示可见性与写入方式、不显示备选。 */
  compact?: boolean;
}) {
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  // 保存成功后快照更新，本行可能随之重建；await 返回后先看是否还挂着。
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  const draft = seatDraft(node);
  const { missing, invalid, reason, recommended, presetFixed } = seatRowState(node);

  const run = async (action: () => Promise<ModeEntry>) => {
    setSaving(true);
    setError('');
    onBusyChange(true);
    try {
      await submit(action);
    } catch (err) {
      if (mounted.current) setError(String(err));
    } finally {
      if (mounted.current) setSaving(false);
      onBusyChange(false);
    }
  };

  const save = (next: SeatDraft) => {
    const seat = seatFromDraft(next);
    if (seat) void run(() => commands.configSetSeat(host, mode.id, stage, index, seat));
  };
  const clear = () => void run(() => commands.configClearSeat(host, mode.id, stage, index));
  const focusOptions = node.focusOptions ?? [];
  const saveFocus = (focus: string) => {
    const position = focusIndex(mode.stages, stage, index);
    if (position > 0) void run(() => commands.configSetFocus(host, mode.id, position, focus));
  };

  const disabled = saving || locked || presetFixed;
  const allPersonOptions = optionsWithCurrent(options, draft.personKey);
  const personOptions = mergeLevels(allPersonOptions, draft.personKey, draft.thinking || (node.presetThinking ?? ''));
  // 型号自带思考档位时，「思考」选的是同型号的哪一档；预设的思考强度对这类型号不起作用，不列「预设」。
  const levels = levelChoices(allPersonOptions, draft.personKey);
  const savePerson = (key: string) => {
    const level = levelChoices(allPersonOptions, key).find((item) => item.key === key);
    save({ ...draft, personKey: key, thinking: level?.thinking ?? draft.thinking });
  };
  const fallbackOptions = optionsWithCurrent(options, draft.fallbackKey);

  return (
    <div className={`card-row seat-row${compact ? ' compact' : ''}`}>
      <div className="seat-row-main">
        <span className="seat-row-role">
          <span className="seat-row-stage">{stage}</span>
          {focusOptions.length > 0 ? (
            <>
              {node.role || '未命名角色'}
              <FocusSelect
                options={focusOptions}
                current={node.focus ?? ''}
                disabled={saving || locked}
                onSave={saveFocus}
              />
            </>
          ) : seatRoleText(node.role || '未命名角色', node.focus)}
          {presetFixed && <span className="pill seat-row-tag">预设固定</span>}
        </span>
        {!compact && <span className="card-sub">{node.visibility} · {node.write}</span>}
      </div>
      <div className="seat-row-controls">
        <ModelPicker
          value={missing ? '' : draft.personKey}
          options={personOptions}
          placeholder="未选择"
          alert={invalid !== ''}
          empty={missing}
          badge={(
            <>
              {invalid !== '' && <span className="picker-badge alert">{invalid}</span>}
              {recommended && <span className="picker-badge">推荐</span>}
            </>
          )}
          extra={node.seat !== null ? { key: CLEAR_KEY, label: '清除人选' } : null}
          disabled={disabled}
          onSelect={(key) => (key === CLEAR_KEY ? clear() : savePerson(key))}
        />
        {levels.length > 0 ? <select
          className="pill-select seat-row-thinking"
          aria-label="思考"
          title="思考"
          value={draft.personKey}
          disabled={disabled}
          onChange={(event) => savePerson(event.target.value)}
        >
          {levels.map((level) => <option key={level.key} value={level.key}>{`思考 · ${level.label}`}</option>)}
        </select> : <select
          className="pill-select seat-row-thinking"
          aria-label="思考"
          title="思考"
          value={draft.thinking}
          disabled={saving || locked || draft.personKey === ''}
          // 模式写定的位置只能改思考：不带备选与档位，选「预设」即恢复模式写定的值。
          onChange={(event) => save(presetFixed
            ? { ...draft, thinking: event.target.value, fallbackKey: '', tier: '' }
            : { ...draft, thinking: event.target.value })}
        >
          {THINKING_OPTIONS.map((option) => (
            <option key={option.value} value={option.value}>{option.value === '' ? '思考 · 预设' : `思考 · ${option.label}`}</option>
          ))}
        </select>}
        {!compact && <ModelPicker
          value={draft.fallbackKey}
          options={fallbackOptions}
          placeholder="不设"
          icon="fallback"
          label="备选"
          extra={draft.fallbackKey !== '' ? { key: CLEAR_KEY, label: '不设备选' } : null}
          disabled={disabled || draft.personKey === ''}
          onSelect={(key) => save({ ...draft, fallbackKey: key === CLEAR_KEY ? '' : key })}
        />}
      </div>
      {saving && <span className="seat-row-saving">保存中…</span>}
      {reason !== '' && <p className="cfg-error seat-row-error">{reason}</p>}
      {error !== '' && <p className="cfg-error seat-row-error">{error}</p>}
    </div>
  );
}

