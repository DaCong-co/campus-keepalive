# 校园网保活器 · 调查报告（2026-12-29）

> 状态：只做了调查，未写任何代码。等用户拍板。

## 本机现状

- 有线以太网（Realtek PCIe GbE）在线；WLAN 断开。
- 当前 IP `10.5.170.82`，网关 `10.5.0.1`。
- 无 TUN 网卡、WinHTTP 直连（无代理）。
- 没发现任何校园网客户端进程/安装程序 → 靠网页认证。

## 认证方式：Dr.COM ePortal 网页认证

从 Edge 历史记录里找到 portal：

- 登录页：`http://192.168.40.2/a79.htm`（标题「上网登录页」）
- 登录接口：`http://192.168.40.2/eportal/?c=ACSetting&a=Login`（端口 `801`，参数 `url=drappall`）
- 登出接口：`/eportal/?c=ACSetting&a=Logout&ver=1.0`（用不到，工具不实现登出）
- 账号字段：`DDDDD`；密码字段：`upass`
- 成功标志：`Dr.COMWebLoginID_3.htm`；失败标志：`Dr.COMWebLoginID_2.htm`
- 门户声明 `en_md5=0`
- 运营商选项（页面里的 `carrier`）：
  - 校园用户 → 无后缀
  - 校园电信 → `@dx`
  - 校园联通 → `@lt`
  - 校园其他 → 无后缀
- 页面带一堆动态参数：`wlanuserip` / `wlanacname` / `timet` / `ss1~ss6` / `vlanid` / `mip` / `ipm` 等；
  URL 里也出现过 `?wlanuserip=10.5.82.83&wlanacname=`。

### 还没确认的一步

真实的登录 POST 参数字段（`R1/R2/R6/para/0MKKey`、`is_base64encode` 等）在动态加载的资源里，
要抓到一次真实登录提交才能写死。→ 动手前最好做一次 F12 抓包：
F12 → Network → 手动登录一次 → 找到 `eportal/portal/login` 或 `ACSetting&a=Login` 那条，
把 URL + POST body 发我（密码打码即可）。

## 现成开源方案（按规则先找现成的）

| 项目 | 语言 | 匹配度 | 说明 |
|---|---|---|---|
| [kingrichsound/drcom-alive](https://github.com/kingrichsound/drcom-alive) | Python | ★★★★★ | MIT。Windows 托盘；15 分钟物理网卡探测；DPAPI 存密；物理网卡绑定绕 TUN；一次掉线只提交 1 次；30 分钟冷却 + 24h 最多 2 次；默认 notify_only；无 logout 代码 |
| [Dongnb66/campus-net-autologin](https://github.com/Dongnb66/campus-net-autologin) | Python | ★★★ | 支持 srun / Dr.COM 网页 / 自定义 |
| campus-auth(PyPI) | Python | ★★★ | 河南城建 eportal 命令行，断线自动重连 |
| [QueYuxxxx/Dr.Lite](https://github.com/QueYuxxxx/Dr.Lite) | Rust+Tauri | ✗ | Dr.COM `0x` 协议（西安石油大学有线），不是网页 eportal |
| [ZincGluxx/drcom-rs](https://github.com/ZincGluxx/drcom-rs) | Rust | ✗ | 吉林大学 Dr.COM `0x` 协议 |
| [jsy061030/Drcom_JLU_Rust](https://github.com/jsy061030/Drcom_JLU_Rust) | Rust | ✗ | 同上 |

**结论：没有现成的 Rust 版 Dr.COM 网页 eportal 保活器。** 最接近的是 Python 的 drcom-alive。

## 两条路

1. **直接用 drcom-alive**（最省事，但它是 Python，需要 Python 或打包）
2. **照它的设计用 Rust 写一个轻量 exe**（用户原要求）：
   - 因为只是网页 eportal，所以不需要 0x 协议、不需要保活包，就是"探测 + 一次 HTTP 登录"
   - 预计 300 行左右 Rust，单 exe 几百 KB ~ 1.5MB，常驻几 MB 内存

## 如果写 Rust 版：拟议设计

- 周期默认 15 分钟（可配 30）：GET `http://www.msftconnecttest.com/connecttest.txt`，比对 `Microsoft Connect Test`。
- 掉线 → GET portal 登录页 → 解析动态参数 → POST 登录 → 验证结果 → 复测外网。
- 每次掉线只尝试 1 次登录；失败冷却 30 分钟；24h 最多 2 次（防锁号）。
- 凭据用 Windows DPAPI 加密存本机，日志脱敏；不打印密码。
- 手动启动；写日志文件；`--once` 可测试；可选开机自启。
- 不调用 Logout。
- 需要你提供的：
  - 账号 / 密码（或"首次运行时我自己输"）
  - 运营商后缀：校园用户 / 电信 `@dx` / 联通 `@lt`
  - 轮询间隔 15 还是 30 分钟
  - 要不要开机自启
  - F12 那条真实登录请求的 URL + POST body
