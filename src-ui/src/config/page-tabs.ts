// 窗口各页的导航项与记忆：顶栏三项（开始 / 协作记录 / 配置），配置下分本机模型、skill、模式三页。选中的页签存在 localStorage；读写都包 try/catch（隐私模式、
// 存储被禁时访问器本身会抛错），读不到或值不认就用默认。

export type PageTab = 'start' | 'resources' | 'skill' | 'modes' | 'runs';

/** 顶栏导航的三项：开始、协作记录、配置。配置下再分本机模型、skill、模式三页（CONFIG_SECTIONS），
 *  记住的仍是具体页。 */
export type NavItem = 'start' | 'runs' | 'config';

export const NAV_ITEMS: ReadonlyArray<{ id: NavItem; label: string }> = [
  { id: 'start', label: '开始' },
  { id: 'runs', label: '协作记录' },
  { id: 'config', label: '配置' },
];

export type ConfigSection = 'resources' | 'skill' | 'modes';

export const CONFIG_SECTIONS: ReadonlyArray<{ id: ConfigSection; label: string }> = [
  { id: 'resources', label: '本机模型' },
  { id: 'skill', label: 'skill' },
  { id: 'modes', label: '模式' },
];

/** 所有页（挂载与记忆用）。 */
export const PAGE_TABS: ReadonlyArray<{ id: PageTab; label: string }> = [
  { id: 'start', label: '开始' },
  ...CONFIG_SECTIONS,
  { id: 'runs', label: '协作记录' },
];

export function isConfigSection(tab: PageTab): tab is ConfigSection {
  return CONFIG_SECTIONS.some((section) => section.id === tab);
}

/** 页属于顶栏哪一项。 */
export function navOf(tab: PageTab): NavItem {
  return isConfigSection(tab) ? 'config' : tab;
}

/** 首次打开（没存过页签）进「开始」。 */
export const DEFAULT_PAGE_TAB: PageTab = 'start';
export const PAGE_TAB_STORAGE_KEY = 'aicross.page-tab';
/** 点「配置」时打开上次看的那一页；没看过进模式页。 */
export const CONFIG_SECTION_STORAGE_KEY = 'aicross.config-section';
export const DEFAULT_CONFIG_SECTION: ConfigSection = 'modes';

type TabStorage = Pick<Storage, 'getItem' | 'setItem'>;

/** 取 window.localStorage；访问器抛错或没有 window 时为 null。 */
export function pageTabStorage(): TabStorage | null {
  try {
    return typeof window === 'undefined' ? null : window.localStorage;
  } catch {
    return null;
  }
}

/** 各页挂载后常驻、切页签或打开查看页只隐藏：探测、测试连接、安装进行中切走再切回，
 * 页内的执行状态仍在，同一时间只跑一个不被绕过；切回时先显示已有数据、后台静默刷新，
 * 不再整页「读取中…」（TASK-58）。 */
export function keepsMounted(tab: PageTab): boolean {
  return tab === 'start' || tab === 'resources' || tab === 'skill' || tab === 'modes' || tab === 'runs';
}

export function isPageTab(value: unknown): value is PageTab {
  return PAGE_TABS.some((tab) => tab.id === value);
}

export function readPageTab(storage: TabStorage | null): PageTab {
  try {
    const value = storage?.getItem(PAGE_TAB_STORAGE_KEY);
    return isPageTab(value) ? value : DEFAULT_PAGE_TAB;
  } catch {
    return DEFAULT_PAGE_TAB;
  }
}

export function writePageTab(storage: TabStorage | null, tab: PageTab): void {
  try {
    storage?.setItem(PAGE_TAB_STORAGE_KEY, tab);
  } catch {
    /* 存不进去只是下次回默认页签，不影响当前页面 */
  }
}

export function readConfigSection(storage: TabStorage | null): ConfigSection {
  try {
    const value = storage?.getItem(CONFIG_SECTION_STORAGE_KEY);
    return CONFIG_SECTIONS.find((section) => section.id === value)?.id ?? DEFAULT_CONFIG_SECTION;
  } catch {
    return DEFAULT_CONFIG_SECTION;
  }
}

/** 记住页签；是配置下的页时同时记为「配置」的上次位置。 */
export function rememberTab(storage: TabStorage | null, tab: PageTab): void {
  writePageTab(storage, tab);
  if (!isConfigSection(tab)) return;
  try {
    storage?.setItem(CONFIG_SECTION_STORAGE_KEY, tab);
  } catch {
    /* 同 writePageTab */
  }
}
