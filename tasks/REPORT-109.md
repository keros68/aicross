# REPORT-109：桌面端轻量只读 Diff 审阅与批注导出（M4-A）

## 改了什么

1. **零 Monaco 轻量统一 Diff 解析与渲染**：
   - 新增 `src-ui/src/viewer/diff-parse.ts`：纯 TypeScript 统一 diff 解析器（支持多文件、新增/删除/重命名、二进制标记、hunk 双列行号与增删行统计，零新增 npm 依赖）。
   - 新增 `src-ui/src/viewer/DiffViewer.tsx` 与 `src-ui/src/viewer/RunViewer.css` 样式：在 `RunViewer.tsx` 节点产物区替代 `<pre>`，支持逐文件折叠/展开全部/收起全部、双列等宽行号、点击单行或按住 Shift 选同文件行段写本地批注。
2. **独立实现的行号重映射纯算法**：
   - 新增 `src-ui/src/viewer/diff-comment-remap.ts`：公共前后缀剥离 + 编辑窗外精确平移 + 编辑窗内唯一精确片段重定位；命中 0 次或多次歧义时返回 `null` 拒绝错误贴附。
3. **只读修正指令与 Worktree 命令导出（严守窗口边界）**：
   - 新增 `src-ui/src/viewer/diff-export.ts`：生成结构化 Markdown 修正指令（含 `run_id`、`node_id`、受控分支、冻结提交号与 `path:Lstart-Lend`）和可复制的 `aicross merge` / `aicross discard` 命令，一键复制回宿主对话或终端执行，窗口内不直接派发或合并。
   - 更新 `src-ui/src/tauri.ts`：`RunViewArtifacts` 对齐后端 `src/run_view.rs` 新增可选只读字段（`branch`、`baseCommit`、`candidateCommit`、`mergeStatus`、`mergedCommit`）。

## 包体与构建对比（同机同构建模式 `tsc -b && vite build`）

| 指标 | M4-A 前基线 | M4-A 后 | 增量 |
| :--- | :--- | :--- | :--- |
| `dist/assets/index-*.js` | 154.95 kB（gzip 49.21 kB） | 164.63 kB（gzip 52.19 kB） | +9.68 kB（gzip +2.98 kB） |
| `dist/assets/index-*.css` | 43.96 kB（gzip 8.38 kB） | 47.82 kB（gzip 8.99 kB） | +3.86 kB（gzip +0.61 kB） |
| `vendor` / `react` chunks | 168.52 kB / 189.63 kB | 168.52 kB / 189.63 kB | 0（零新增依赖、零 Monaco） |
| 构建耗时 | 312 ms | 252 ms | 无劣化 |

## 怎么验证的

1. `cd src-ui && npx tsc --noEmit`：exit 0。
2. `cd src-ui && npx vitest run`：29 个测试文件、299 条测试全部通过（含新增 `diff-parse.test.ts`、`diff-comment-remap.test.ts`、`diff-export.test.ts` 共 7 条）。
3. `cd src-ui && npm run build`：exit 0，产物尺寸见上表。
4. `python scripts/copy-audit.py`：在全部新增及改动文件上 0 命中。

## 没做什么 / 不确定处

- 本期只交付 M4-A（桌面端只读 Diff 审阅与批注导出）；M4-B（OpenCode / DSH / Hermes / Gemini 四新宿主接入）按修订路线图延后按需推进。
- 批注当前保留在查看页会话态用于即看即复制，不写入图文件或后端磁盘；跨轮次行号重映射纯算法已单测验证，后续若需要跨刷新持久化批注再接入。
