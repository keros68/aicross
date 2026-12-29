# TASK-109：桌面端轻量只读 Diff 审阅与批注导出（M4-A）

来源：`docs/research/BENCHMARK-ORCHESTRATION-CONTROL-PLANE-2026-12.md`（M4-A = P2-1）。

## 目标

1. **零 Monaco 的轻量多文件 Diff Hunk 渲染**：
   - 在 `src-ui/src/viewer/` 新增纯 TypeScript 统一 diff 解析器 `diff-parse.ts` 与可折叠多文件 Diff 视图 `DiffViewer.tsx`，替代 `RunViewer.tsx` 中原本的 `<pre>{node.artifacts.diff}</pre>`。
   - 保持零新增第三方依赖（零 Monaco），记录同平台构建产物包体对比。
2. **独立实现的行号漂移重映射算法**：
   - 新增 `src-ui/src/viewer/diff-comment-remap.ts`，独立实现「公共前后缀剥离 + 编辑窗外精确平移 + 编辑窗内唯一片段匹配」算法。
   - 无法唯一匹配（0 次或多次命中）时返回 `null` 拒绝错误重定位，标为过期批注。
3. **行级/行段批注与结构化修正指令导出（严守窗口只读边界）**：
   - 支持点击单行或按住 Shift 选择同文件行段记下本地审阅批注，并一键复制结构化 Markdown 修正指令（含 `run_id`、`node_id`、分支、冻结提交号与 `path:Lstart-Lend`）交回宿主对话派发。
   - 展示受控 worktree 信息（分支、候选提交号、合并状态）及可复制的 `aicross merge` / `aicross discard` 命令，**绝不在窗口内直接调模型或执行合并/派发**。
4. **遵循界面文案与视觉纪律**：
   - 1px 边框分块、无阴影、IBM Plex Mono 等宽行号、全角中文标点、2–6 字动词按钮、无 emoji、无内部词。

## 验收标准

- Vitest 覆盖：
  1. `diff-parse.test.ts`：多文件、新增/删除/重命名、多 hunk 行号计算与空 diff。
  2. `diff-comment-remap.test.ts`：前后缀精确映射、编辑窗内唯一匹配重定位、歧义重复内容返回 `null` 拒错位、已删除内容返回 `null`。
  3. `diff-export.test.ts`：单行/行段 Markdown 导出格式、冻结提交号绑定与可复制 CLI 命令。
- `cd src-ui && npx tsc --noEmit && npx vitest run && npm run build` 全部通过。
- `python scripts/copy-audit.py` 在新增与改动文件上 0 命中。
