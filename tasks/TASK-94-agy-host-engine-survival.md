# TASK-94 在 Antigravity 里发起派发时，后台引擎不被结束、不走临时代理

## 背景

宿主为 agy 的两次引擎派发（2026-12-08、12-10）都在开始后十几秒失败，原因「引擎进程已退出」，节点停在草稿。用户反馈 agy 1.5.25 起，run_command 给每条命令注入临时代理（`http_proxy`/`https_proxy` 指向 127.0.0.1 随机端口）和 9 个指向 `%TEMP%\proxy_cert_*.pem` 的证书变量，会打断 wss 与部分 HTTPS 连接；agy 侧无法关闭。

## 要做

1. 每条 aicross 命令启动时识别这层注入（至少一个证书变量指向 `proxy_cert_*.pem`），去掉注入的证书变量和回环地址上、与用户原值不同的代理变量，Windows 上从注册表的用户与系统环境变量恢复原值。没识别出注入时不改环境。
2. 识别出注入时，后台引擎改用宿主进程树之外的方式创建，使它在宿主命令结束后继续运行。
3. skill 的 `dispatch.py` 与 ACP 探测给子进程的环境做同样的清理。

## 不做

- 不写死任何代理端口；不从系统代理设置（Internet Settings）合成代理变量。
- 不改其他宿主下的启动方式。

## 验证

- `cargo test`、`python -m unittest discover -s skills/ai-cross/tests`
- 真机：在 agy 里跑探针确认结束进程的方式；在 agy 里用新构建的 aicross 发起一次真实派发，确认 agy 退出后引擎跑完。
