import { describe, expect, it } from 'vitest';
import {
  CONFIG_SECTIONS,
  NAV_ITEMS,
  navOf,
  readConfigSection,
  rememberTab,
  DEFAULT_PAGE_TAB,
  PAGE_TABS,
  PAGE_TAB_STORAGE_KEY,
  keepsMounted,
  readPageTab,
  writePageTab,
} from '../page-tabs';

function memoryStorage(initial: Record<string, string> = {}) {
  const data = { ...initial };
  return {
    data,
    getItem: (key: string) => (key in data ? data[key] : null),
    setItem: (key: string, value: string) => { data[key] = value; },
  };
}

const throwing = {
  getItem: () => { throw new Error('denied'); },
  setItem: () => { throw new Error('denied'); },
};

describe('页签', () => {
  it('顶栏是开始、协作记录、配置，配置下是本机模型、skill、模式，首次打开进开始', () => {
    expect(NAV_ITEMS.map((item) => item.label)).toEqual(['开始', '协作记录', '配置']);
    expect(CONFIG_SECTIONS.map((item) => item.label)).toEqual(['本机模型', 'skill', '模式']);
    expect(PAGE_TABS.map((tab) => tab.label)).toEqual(['开始', '本机模型', 'skill', '模式', '协作记录']);
    expect(DEFAULT_PAGE_TAB).toBe('start');
    expect(navOf('skill')).toBe('config');
    expect(navOf('runs')).toBe('runs');
  });

  it('点配置回到上次看的配置页，没看过进模式页', () => {
    const storage = memoryStorage();
    expect(readConfigSection(storage)).toBe('modes');
    rememberTab(storage, 'resources');
    expect(readConfigSection(storage)).toBe('resources');
    rememberTab(storage, 'runs');
    expect(readConfigSection(storage)).toBe('resources');
    expect(readPageTab(storage)).toBe('runs');
    expect(readConfigSection(throwing)).toBe('modes');
    expect(() => rememberTab(throwing, 'skill')).not.toThrow();
  });

  it('写入后读回同一页签', () => {
    const storage = memoryStorage();
    writePageTab(storage, 'runs');
    expect(storage.data[PAGE_TAB_STORAGE_KEY]).toBe('runs');
    expect(readPageTab(storage)).toBe('runs');
    writePageTab(storage, 'modes');
    expect(readPageTab(storage)).toBe('modes');
  });

  it('没存过或值不认时用默认', () => {
    expect(readPageTab(memoryStorage())).toBe('start');
    expect(readPageTab(memoryStorage({ [PAGE_TAB_STORAGE_KEY]: 'terminal' }))).toBe('start');
    expect(readPageTab(null)).toBe('start');
    expect(readPageTab(memoryStorage({ [PAGE_TAB_STORAGE_KEY]: 'resources' }))).toBe('resources');
  });

  it('各页都常驻', () => {
    expect(keepsMounted('start')).toBe(true);
    expect(keepsMounted('resources')).toBe(true);
    expect(keepsMounted('modes')).toBe(true);
    expect(keepsMounted('skill')).toBe(true);
    expect(keepsMounted('runs')).toBe(true);
  });

  it('读写抛错时回默认，不向外抛', () => {
    expect(readPageTab(throwing)).toBe('start');
    expect(() => writePageTab(throwing, 'resources')).not.toThrow();
    expect(() => writePageTab(null, 'resources')).not.toThrow();
  });
});
