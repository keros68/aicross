# 外派材料与宿主分工

## 行为

执行、方案和审查只使用明确指定的任务、材料及各节点配置允许的上下文。项目的已定事项保留在本地，可按授权显式提供。独立盲审只提供原始证据及中性要求。技能按宿主实际能力选择内部代理，外派前核对人员、材料和费用，结果说明核验、独立性和未决问题。

## Windows 核验

- 在 skills/ai-cross 运行 python -B -m unittest discover -s tests -p test_dispatch.py，输出为 Ran 79 tests，OK (skipped=1)。跳过项是需创建符号链接的 Codex 隔离测试。材料范围回归覆盖默认排除、显式文件的预览与脱敏、执行及方案输入。测试使用本地拦截的请求，没有发送至外部模型。
- 在仓库根目录运行 cargo test --offline engine::，114 passed，0 failed，1 ignored。忽略的是供管道测试调用的中介进程。盲、共享及指定上游节点的材料范围均已核对。
- cargo test --offline add_decided_creates_and_appends_to_sections，1 passed。保留本地决定管理能力。
- python -B scripts/sync-skill.py，内置包 23 个文件与源码逐字节一致。git diff --check 通过。

未在 macOS 验证，未做外部模型联调、打包、安装或发布。已安装版本的实际行为需按版本另行确认。
