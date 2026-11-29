// 软件版本与更新的视图判定（TASK-88）：把顶栏按钮与浮层的状态文案拆成纯函数，
// 启动自动检查失败时顶栏保持安静，点开浮层才展示失败原因与手动重试入口。

import type { AppUpdateAvailable } from '../../tauri';

/** 显示用的版本号：修订号为 0 时省掉（2.0.0 → 2.0），其余原样。安装包与更新比较仍用完整的三段版本。 */
export function shortVersion(version: string): string {
  const match = /^(\d+\.\d+)\.0$/.exec(version.trim());
  return match ? match[1] : version.trim();
}

export interface AppUpdateModel {
  current: string;
  available: AppUpdateAvailable | null;
  checking: boolean;
  checked: boolean;
  checkError: string;
  progress: string | null;
  installError: string;
}

export interface TriggerView {
  visible: boolean;
  primary: boolean;
  label: string;
  title: string;
}

export function triggerView(model: AppUpdateModel): TriggerView {
  const currentTitle = model.current !== '' ? `当前版本 ${shortVersion(model.current)}` : '';
  if (model.progress !== null) {
    return {
      visible: true,
      primary: true,
      label: model.progress,
      title: currentTitle || model.progress,
    };
  }
  if (model.installError !== '') {
    return {
      visible: true,
      primary: true,
      label: '更新失败，重试',
      title: model.installError,
    };
  }
  if (model.available !== null) {
    const label = `更新到 ${shortVersion(model.available.version)}`;
    return {
      visible: true,
      primary: true,
      label,
      title: currentTitle || label,
    };
  }
  if (model.current === '') {
    return { visible: false, primary: false, label: '', title: '' };
  }
  return {
    visible: true,
    primary: false,
    label: `v${shortVersion(model.current)}`,
    title: '软件版本与更新',
  };
}

export function popoverStatus(model: AppUpdateModel): { text: string; alert: boolean } {
  if (model.available !== null) {
    if (model.installError !== '') return { text: model.installError, alert: true };
    if (model.progress !== null) return { text: model.progress, alert: false };
    if (model.checking) return { text: '正在检查更新…', alert: false };
    if (model.checkError !== '') return { text: model.checkError, alert: true };
    return { text: '', alert: false };
  }
  if (model.checking) return { text: '正在检查更新…', alert: false };
  if (model.checkError !== '') return { text: model.checkError, alert: true };
  if (model.checked) return { text: '已是最新版本', alert: false };
  return { text: '未检查更新', alert: false };
}

export function downloadProgressText(downloaded: number, total: number | null): string {
  if (total !== null && total > 0) {
    const percent = Math.min(100, Math.floor((downloaded / total) * 100));
    return `下载中 ${percent}%`;
  }
  return '下载中…';
}
