// model-level.ts — agy 把每个思考档位列成一个独立型号（gemini-4-carbon-low / -medium / -high）。
// 界面上合并成一个型号，档位放到「思考」下拉里选；保存的仍是带后缀的型号，引擎按后缀决定思考强度。

import type { SeatOption } from './config-view';

/** 档位从低到高。thinking 是同一档在人选里的写法，换到别的 agent 或用备选时沿用。 */
const LEVELS = [
  { id: 'low', label: '低', thinking: '低' },
  { id: 'medium', label: '中', thinking: '中' },
  { id: 'high', label: '高', thinking: '高' },
  { id: 'xhigh', label: '超高', thinking: '超高' },
  { id: 'max', label: '最高', thinking: '超高' },
] as const;

export interface LevelChoice {
  /** 该档位对应型号的选项 key。 */
  key: string;
  label: string;
  thinking: string;
}

/** 拆出型号末尾的档位；不是 agy 或没有档位后缀时为 null。 */
function splitLevel(option: Pick<SeatOption, 'agent' | 'model'>): { base: string; rank: number } | null {
  if (option.agent !== 'agy') return null;
  const rank = LEVELS.findIndex((level) => option.model.endsWith(`-${level.id}`));
  return rank < 0 ? null : { base: option.model.slice(0, -LEVELS[rank].id.length - 1), rank };
}

/** key 所指型号的同型号各档位，从低到高；型号不带档位时为空数组。 */
export function levelChoices(options: SeatOption[], key: string): LevelChoice[] {
  const current = options.find((option) => option.key === key);
  const base = current ? splitLevel(current)?.base : undefined;
  if (base === undefined) return [];
  return options
    .flatMap((option) => {
      const split = splitLevel(option);
      return split?.base === base ? [{ option, rank: split.rank }] : [];
    })
    .sort((a, b) => a.rank - b.rank)
    .map(({ option, rank }) => ({ key: option.key, label: LEVELS[rank].label, thinking: LEVELS[rank].thinking }));
}

/** 同型号的各档位合并成一项。当前人选所在的型号用当前值；其余取 thinking 对应的档位，
 *  没有这一档时取更低的最近一档，再没有取最低档；thinking 为空按「中」。
 *  当前值已不可用时单独保留，其余档位照常合并。 */
export function mergeLevels(options: SeatOption[], currentKey: string, thinking: string): SeatOption[] {
  const found = LEVELS.findIndex((level) => level.thinking === thinking);
  const wanted = found >= 0 ? found : thinking === '关' ? 0 : 1;
  const merged: SeatOption[] = [];
  const done = new Set<string>();
  for (const option of options) {
    const split = splitLevel(option);
    if (!split) {
      merged.push(option);
      continue;
    }
    if (option.disabled) {
      merged.push({ ...option, label: split.base });
      continue;
    }
    if (done.has(split.base)) continue;
    done.add(split.base);
    const family = options
      .filter((item) => !item.disabled && splitLevel(item)?.base === split.base)
      .map((item) => ({ item, rank: splitLevel(item)?.rank ?? 0 }))
      .sort((a, b) => a.rank - b.rank);
    const pick = family.find(({ item }) => item.key === currentKey)
      ?? family.filter(({ rank }) => rank <= wanted).at(-1)
      ?? family[0];
    merged.push({ ...pick.item, label: split.base });
  }
  return merged;
}
