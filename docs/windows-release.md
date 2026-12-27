# QuickDesk 0.2.6 Windows 桌面

Windows 工作区使用 Tauri。发行 ZIP 解压后运行 quickdesk.exe。程序按需释放内置的 QuickRDP 和 QuickView。保留系统 RDP 作为设备级选项，构建和运行无需 .NET。

QuickRDP 工作区支持双屏标签、拆窗、会话内改屏和网络中断后的有限重连。鼠标触及全屏顶部时，工具条滑入，远端画面保持尺寸并下移。WebView2 浏览器退出后，主界面重建；远控工作区先转移原生画面面板，再重建工具条和标签。

## 构建

在 Windows 安装 Rust MSVC、Visual Studio C++ 桌面工具、Windows SDK、WebView2、Node、pnpm 和 PowerShell 7。依次执行：

    pnpm --dir ui install --frozen-lockfile
    pnpm --dir ui build
    pwsh -NoProfile -File scripts/package-windows.ps1

产物在 target/windows-release。分发 quickdesk-windows-x64.zip。已有安装保留旁边的 quickdesk.json。覆盖程序文件前退出对应的旧客户端。

## 调试和回归

QuickDesk-Dev.cmd 启动隔离 Dev。使用 scripts/dev.ps1 -BuildOnly 构建。需要调试符号时传入 -DebugBuild。Dev 配置和 WebView 数据存放在 .dev-run，独立于已安装客户端。

发布前在专用测试机验证旧版覆盖升级和回退。使用有独立应用标识和配置的验收副本连接专用 Win11 VM，检查全屏、键鼠、中文、双屏和异常断开后的恢复，核对原标签和会话。结束测试副本的 WebView2 浏览器进程，核对主进程、渲染进程和原 TCP 连接。保留发行包的内嵌组件校验结果。

0.2.6 候选包的 ZIP 为 8.33 MiB。发行版 59 项测试和 QuickRDP 76 项常规测试通过。专用 Win11 VM 上的 0.2.5 覆盖升级和回退均保留测试设备、设置和身份。

原样发行包的 WebView2 浏览器退出后，主界面约 1.6 秒恢复。隔离发行副本的两个双屏工作区窗口约 1.1 秒恢复，原 TCP 连接及渲染进程保持。切断测试 TCP 转发 3.25 秒后，从切断到两窗恢复约 4.4 秒。VM 日志确认重新进入同一个 Windows 会话，窗口、标签和显示布局保持。

QuickRDP 登录窗口可选择「记住密码」。首次登录成功后，密码按设备存入主控 Windows 用户的凭据管理器。下次连接同一设备时可留空密码。可以从登录窗口选择「忘记已保存的密码」。系统远程桌面仍使用 Windows 自己的登录流程。
