# 光屿 · Gemini App 一键修图

解压光屿修图 Windows 便携版，在可写的目录中运行 `LumaIsle.exe`。首次使用请在光屿里初始化配对，再到 Chrome 加载扩展。整套更新时请保留原扩展目录和本机生成的配对文件。

## 从旧版更新

1.1.3 版助手会区分登录提示、加载超时和输入框尚未就绪。旧助手仍可连接。若要使用新版等待逻辑，请先结束正在执行的生成任务，将本机原有的 `pair.js` 保留在新版本的 `LumaIsleChrome` 目录中，再在 Chrome 的扩展程序页加载该目录。浏览器若仍显示旧版，可先停用旧助手，随后载入新版。使用同一个目录原位更新时，保留 `pair.js` 并点击「重新加载」即可。切勿把配对文件发给别人。

助手确认网页就绪后才会操作。遇到图片生成超时，请先检查原对话，存在成片时优先取回，避免重复发送。

## 首次连接

1. 在日常 Chrome 确认 [Gemini 网页版](https://gemini.google.com/app) 登录的是订阅账号，能正常打开新对话。如果同时使用几个 Chrome 个人资料，请在光屿打开网页所用的那一个里加载助手。使用 Google 默认账号。
2. 在光屿顶部点「订阅修图」→「Gemini App」→「安装助手」。光屿会打开扩展管理页和本机目录。在 `chrome://extensions/` 打开开发者模式，点击「加载已解压的扩展程序」，选择整个 `LumaIsleChrome` 目录。首次运行自动生成本机配对文件 `pair.js`，不需要填写任何密码或 API Key。不要分发本机生成的配对文件。
3. 在光屿点「检查连接」。正常时会在 Chrome 打开一个空白 Gemini 对话，光屿显示已连接。这一步不附图、不发送消息，也无法判断剩余生图次数。若浏览器弹出网站授权或条款提示，请先自行核对并处理。

## 使用

打开照片，选择整图、局部蒙版或扩图，填写编辑要求，点「准备图片并预览」。这一步在本机运行。预览有时包含整张原图，确认画面及提示词适合发送后再继续。

点击 **一键修图 · Gemini App** 就会向新开的 Gemini 网页附加预览的图 1 和可选的蒙版图 2，填入提示词并点击一次发送。网站添加附件时就可能上传图片。等待期间保留该标签，不要编辑输入框或切换对话，也不要在其他 Gemini 标签同时下载图片。光屿只等待这条回复中的单张成片，点击页面的原图下载按钮，取回后按底稿尺寸和原始软蒙版合成。检查效果后可以另存或添加为独立图层，扩图另存。

Chrome 下载设置如果选择了每次都询问保存位置，需要在浏览器里确认。为全自动回图，使用 Chrome 默认自动保存行为并保留扩展建议的文件名。原始下载会留在下载目录的 `LumaIsle` 子目录，任务目录里也保留副本，不覆盖原照片。

如果网页已生成图片但未取回，先使用「取回上次成片 · 不重新生成」。光屿只在已记录该任务的 Gemini 对话编号时显示此按钮。重开任务目录后也可使用，助手只检查已有对话和唯一匹配的回复，重新下载，不会附图或发送消息。若对话已被删除、增加了其他轮次或回复里有多张候选图，会停止自动回贴。请不要在等待取回时再点「一键修图」，以免产生新的用量。

## 使用范围和故障处理

- 助手只在收到配对的光屿任务后才调用网页。权限用于访问本机临时任务页、操作 Gemini 新标签以及识别下载的原始图片。Chrome 的下载权限覆盖浏览器下载事件，助手仅在任务下载阶段匹配 Gemini 来源，按下载编号接收，其他文件不会交给光屿。不读取登录信息，不调用 Antigravity、第三方中转站或开发者 API。
- 用量由 [Gemini 应用](https://support.google.com/gemini/answer/16275805?hl=zh-Hans) 及账号设置决定。工具不购买点数，不自动换账号或重试。网页出现验证、限制、草稿、附件数不对、多个成片或下载名变化时会停止。取消等待无法撤销已经提交到 Google 的请求。先检查原对话再决定是否重试。
- 如果连接失败，请检查扩展是否启用、网站权限和 Chrome 个人资料。更新后在扩展管理页重新加载。移动安装目录时应从新位置重新加载。可随时在该页移除助手。网页控件发生变化时可能需要更新扩展。原有「复制提示词」「复制附件」「选择下载的成片」保留作手动备用。
- 软件只在任务期间监听本机回环地址的临时端口。命令行 `gemini-app-check` 用于自检，`gemini-app-edit --task DIR --confirm-send` 会实际发送一次。旧命令 `gemini-edit` 仍使用 Antigravity。

## 实现依据

网页操作为非官方集成。参考 [OmniImageAutoGen 的 Gemini 适配器](https://github.com/fangwangme/OmniImageAutoGen/blob/3e360ba01eeeeac987c1dc352c0d118f2c3e2161/src/content/adapters/gemini.ts)、[Nano-Banana-Flow1 的附件流程](https://github.com/heavnd4/Nano-Banana-Flow1/blob/588ba4a9d16156283a1ff4e9c5383f765ffc33fa/content.js#L673-L736) 和 [gemini-auto-images 的上传确认流程](https://github.com/sonlovinbot/gemini-auto-images/blob/85d97cf2533110b41bb5c1b04452c094e88edccd/sidepanel/gemini-executor.js)。光屿独立实现单任务网页操作与桌面回贴，无需安装这些项目或 Node.js。详情见 [Chrome 扩展安装](https://developer.chrome.com/docs/extensions/get-started/tutorial/hello-world)、[扩展消息](https://developer.chrome.com/docs/extensions/develop/concepts/messaging)和[浏览器下载事件](https://developer.chrome.com/docs/extensions/reference/api/downloads)。
