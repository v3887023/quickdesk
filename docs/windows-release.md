# QuickDesk 0.2.6 Windows 桌面

Windows 工作区使用 Tauri。发行 ZIP 解压后运行 quickdesk.exe。程序按需释放内置的 QuickRDP、QuickView 和桌面共享组件。保留系统 RDP 作为设备级选项。桌面共享组件使用 Windows 自带的 .NET Framework 4.x 和 Windows Desktop Sharing API。

QuickRDP 工作区支持双屏标签、拆窗、会话内改屏和网络中断后的有限重连。鼠标触及全屏顶部时，工具条滑入，远端画面保持尺寸并下移。WebView2 浏览器退出后，主界面重建；远控工作区先转移原生画面面板，再重建工具条和标签。

## 加入现有会话

1. 在已登录的 Windows 远程桌面里运行新版 QuickDesk 并开启被控。仅运行在 Session 0 的开机后台任务不能显示授权窗口。
2. 第二台主控在已配对的 Windows RDP 设备上选择「更多操作 → 加入现有会话」。无需填写 Windows 登录密码。当前只允许一位加入者，使用独立窗口。
3. 当前桌面会显示对方的配对名称。选择「允许控制」后，对方可以看到整个桌面并使用鼠标和键盘。拒绝或 30 秒不操作均不会共享。若 Windows 提示是否允许 QuickDeskShare 入站访问，可点「取消」，中继无需放行。
4. 点击桌面左上角的「结束共享」按钮或关闭加入者窗口即可结束。重新加入需要再次同意。

主控和被控端共用原有配对、公钥校验和中继。主控不指定被控端临时端口。被控端只连接本机 Windows 刚创建的共享服务，通过已认证加密通道传递一次性邀请。加入端替换邀请内的地址，只让系统查看器连接本地回环端口。共享窗口由内置 QuickDeskShare.exe 承载，无需虚拟网卡。

相关入口为 ui/src/components/DevicesView.tsx、src/commands/connections.rs、src/rdp/session.rs、src/sharing.rs、src/protocol/host.rs 和 windows/sharing/Share.cs。回归时用两个配对身份连接同一设备，核对同一被控 PID 的两条公网中继，验证拒绝、同意、双向输入、退出、再加入和主动结束。每次确认初始 RDP 连接建立时间保持不变。

## 构建

在 Windows 安装 Rust MSVC、Visual Studio C++ 桌面工具、Windows SDK、.NET Framework 4.8 SDK 工具（TlbImp.exe）、WebView2、Node、pnpm 和 PowerShell 7。依次执行：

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

## 2026-12-27 双主控公网中继验收

使用同一候选 ZIP 在三台专用 Win11 VM 上验收。被控端拦截来自两台主控局域网地址的入站连接。两组配对身份使用同一设备 ID，被控端同一个 quickdesk.exe 同时持有两条到公网中继 TCP 21117 的连接。共享组件只处理本机的授权和桌面，不注册第二个设备。

第一台通过 QuickRDP 登录，第二台从设备菜单加入。Windows 防火墙提示出现时点取消。两边交替点击并输入，两个视图均显示 `123-B-456-OK`。第二台关闭窗口，第一台继续输入。第二台再次加入并操作后，第一台主动结束共享。原有 RDP 和中继连接的端口、建立时间保持不变，两个共享组件均退出。

重新加入时发生过一次 12 秒超时。第二台日志停在 relay_connect，被控端已连接中继并等待握手，尚未发出授权请求。手动重试通过。未在跨地域网络长测。
