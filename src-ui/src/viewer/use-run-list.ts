// 协作记录列表：外壳读一次、全窗口共用（顶栏的进行中数、开始页的最近记录、协作记录页）。
// 派发在宿主里发生，窗口可见时每 5 秒刷一次；不可见时暂停，恢复可见立即刷一次。
// 终态记录不变，代价是一次目录读取。

import { useCallback, useEffect, useState } from 'react';
import { commands, type RunListItem } from '../tauri';

export interface RunList {
  /** null 为还没读到过。 */
  runs: RunListItem[] | null;
  error: string;
  /** 立即重读；返回是否读成功。 */
  reload: () => Promise<boolean>;
}

export function useRunList(enabled: boolean): RunList {
  const [runs, setRuns] = useState<RunListItem[] | null>(null);
  const [error, setError] = useState('');

  const reload = useCallback(async () => {
    try {
      setRuns(await commands.listRuns());
      setError('');
      return true;
    } catch (err) {
      // 读不出来保留旧数据继续重试；从未成功过才显示空状态文案。
      setRuns((current) => current ?? []);
      setError(String(err));
      return false;
    }
  }, []);

  useEffect(() => {
    if (!enabled) return;
    void reload();
    const timer = window.setInterval(() => {
      if (document.visibilityState === 'visible') void reload();
    }, 5000);
    const onVisibilityChange = () => {
      if (document.visibilityState === 'visible') void reload();
    };
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [enabled, reload]);

  return { runs, error, reload };
}

/** 进行中的记录数（顶栏「协作记录」上的数字）。 */
export function runningCount(runs: Pick<RunListItem, 'status'>[] | null): number {
  return (runs ?? []).filter((run) => run.status === 'running').length;
}
