import { describe, expect, it } from 'vitest';
import { optionLabel, optionsWithCurrent, seatKey, type SeatOption } from '../config-view';
import { levelChoices, mergeLevels } from '../model-level';
import { filterOptions } from '../picker';

function option(agent: string, model: string, extra: Partial<SeatOption> = {}): SeatOption {
  return { key: seatKey(agent, null, model), agent, provider: null, model, state: '可用', disabled: false, ...extra };
}
const key = (model: string) => seatKey('agy', null, model);

const options = [
  option('claude', 'opus', { resolved: 'claude-opus-5-6' }),
  option('agy', 'gemini-4-neon-high'),
  option('agy', 'gemini-4-neon-xhigh'),
  option('agy', 'gemini-4-neon-medium'),
  option('agy', 'gemini-4-neon-low'),
  option('agy', 'gemini-4-carbon-medium'),
  option('agy', 'gemini-4-carbon-high'),
  option('agy', 'gemini-pro-orchestrator'),
  option('pi', 'some-model-high'),
];

describe('别名显示实际模型', () => {
  it('显示并能搜到实际型号；没有别名时只显示 id', () => {
    expect(optionLabel(options[0])).toBe('opus · claude-opus-5-6');
    expect(optionLabel(options[8])).toBe('some-model-high');
    expect(filterOptions(options, '5-6').map((item) => item.model)).toEqual(['opus']);
  });
});

describe('agy 型号的思考档位', () => {
  it('同型号合并成一项，只处理 agy，没有档位的保持原样', () => {
    expect(mergeLevels(options, '', '').map(optionLabel)).toEqual([
      'opus · claude-opus-5-6', 'gemini-4-neon', 'gemini-4-carbon', 'gemini-pro-orchestrator', 'some-model-high',
    ]);
  });

  it('当前型号用当前值，其余按思考强度取档，缺这一档时取更低的最近一档', () => {
    const models = (current: string, thinking: string) =>
      mergeLevels(options, current, thinking).filter((item) => item.label).map((item) => item.model);
    expect(models('', '')).toEqual(['gemini-4-neon-medium', 'gemini-4-carbon-medium']);
    expect(models('', '超高')).toEqual(['gemini-4-neon-xhigh', 'gemini-4-carbon-high']);
    expect(models('', '关')).toEqual(['gemini-4-neon-low', 'gemini-4-carbon-medium']);
    expect(models(key('gemini-4-neon-xhigh'), '低')).toEqual(['gemini-4-neon-xhigh', 'gemini-4-carbon-medium']);
  });

  it('档位从低到高，只列该型号有的；其他型号没有档位', () => {
    expect(levelChoices(options, key('gemini-4-neon-high')).map((item) => item.label)).toEqual(['低', '中', '高', '超高']);
    expect(levelChoices(options, key('gemini-4-carbon-high')).map((item) => item.label)).toEqual(['中', '高']);
    expect(levelChoices(options, key('gemini-pro-orchestrator'))).toEqual([]);
    expect(levelChoices(options, seatKey('pi', null, 'some-model-high'))).toEqual([]);
  });

  it('当前档位已不可用时单独保留，仍可改选同型号的其他档位', () => {
    const current = key('gemini-4-carbon-low');
    const all = optionsWithCurrent(options, current);
    const carbon = mergeLevels(all, current, '低').filter((item) => item.label === 'gemini-4-carbon');
    expect(carbon.map((item) => [item.model, item.disabled])).toEqual([
      ['gemini-4-carbon-medium', false], ['gemini-4-carbon-low', true],
    ]);
    expect(levelChoices(all, current).map((item) => item.label)).toEqual(['低', '中', '高']);
  });
});
