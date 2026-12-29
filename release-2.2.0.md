# 光屿修图 · LumaIsle 2.2.0

[下载 Windows x64 便携包](https://github.com/chenjiangzi/LumaIsle/releases/download/v2.2.0/LumaIsle-2.2.0-Windows-x64.zip)　·　[SHA-256](https://github.com/chenjiangzi/LumaIsle/releases/download/v2.2.0/LumaIsle-2.2.0-Windows-x64.zip.sha256)　·　[操作指南](https://github.com/chenjiangzi/LumaIsle/blob/v2.2.0/docs/pro-engine.md)　·　[回归数据](https://github.com/chenjiangzi/LumaIsle/blob/v2.2.0/docs/regression-220.json)

## 本版改动

- 批量导出先规划全部目标文件名。覆盖模式下，同一批次生成同名目标会在渲染前拒绝。非覆盖模式保留稳定顺序并自动编号，已存在的文件也不会被覆盖。
- 文件名模板拒绝路径分隔符、控制字符、盘符和父目录跳转。原片、硬链接、大小写别名和同目录覆盖保护继续生效。
- 未指定 max-in-flight 时，批处理会读取 Windows 可用物理内存，并抽样输入尺寸，给 RAW、PSD、超分和 AI 降噪使用保守的同时处理数量。显式参数优先。
- 宽色域、16 位分层 PSD、显示器 ICC、双光源标定、风光试修、祛雾、LUT、拾帧清单导入和订阅修图保持 2.1.0 的行为。

## 验证

- 616 项 Rust 与本地模型测试通过。
- 6 组命令行重名、路径和原片保护案例通过。对同一批次的 JPG、PNG 和重复 stem 输入，覆盖模式拒绝冲突，非覆盖模式稳定生成编号。
- 2.1.0 的风光、助手、组照交付、拾帧和色彩工作流重新跑过。便携版验收不会上传照片，也不会读取浏览器凭据。
- 公开包不包含私人照片、个人配置、配对文件或测试缓存。

## 已知范围

自动内存估算是调度建议，不是操作系统级硬内存配额。第三方解码器、显卡驱动和用户同时运行的程序仍会影响实际峰值。Photoshop 桌面端和实体色度计没有纳入自动验收。
