# campus-keepalive —— Dr.COM 校园网保活器

Rust 写的 Windows 单文件 exe，纯 std，无第三方 crate。约 350 KB，常驻几 MB。
超过 15 分钟没网？它会自己重新登录你的 Dr.COM 校园网（ePortal 网页认证）。

## 用法

双击桌面上的 `校园网保活器.exe`（第一次会让你输校园网密码，输入时不回显）。

- 第一次运行：提示输入密码 → 用 Windows DPAPI 加密保存到 `state\password.dpapi`（只有本机当前用户能解密）。
- 之后：每 15 分钟探一次外网；在线就什么都不做；掉线才去登录。
- 关闭：直接关掉那个黑窗口 / 任务管理器结束。

其他参数：

```
campus-keepalive.exe --status        只读看：外网是否通、门户是否在线
campus-keepalive.exe --login-once    立刻做一次检查（掉线就登录一次），然后退出
campus-keepalive.exe --set-password  重设密码
campus-keepalive.exe --help
```

注意 `--status` / `--set-password` 不需要已经保存密码；`--login-once` 和默认常驻需要。

## 文件

| 文件 | 作用 |
|---|---|
| `校园网保活器.exe`（桌面） | 主程序 |
| `state\config.ini` | 配置（可改，改完重启程序） |
| `state\password.dpapi` | 首次运行后生成，DPAPI 加密的密码 |
| `state\campus-keepalive.log` | 运行日志（追加） |
| `src/main.rs`、`Cargo.toml` | 源码 |

## config.ini 说明

```ini
portal_ip=192.168.40.2        # 门户地址
portal_port=80                # 状态查询用 80
login_port=801                # ePortal JSONP 登录端口
interval_minutes=15           # 检测间隔，可改 30
cooldown_minutes=30           # 两次登录尝试之间的最短间隔
account=2025132753            # 学号
carrier_suffix=@telecom       # 运营商：@telecom=电信  @cmcc=移动  @unicom=联通
account_prefix=,0,            # 账号前缀
js_version=4.X                # 本门户 a41.js 默认值
use_base64=0                  # 0=明文 1=base64(user_account/user_password)
login_style=jsonp             # jsonp=新接口 /eportal/portal/login；legacy=老表单
```

## 登录没成功时怎么调

本机门户是 Dr.COM ePortal 4.x（`/eportal/portal/login` JSONP 接口存在，`/drcom/chkstatus` 可用，
`/eportal/portal/online_list` 可用）。**已通过真实掉线验证（2026-12-30 19:33:52）：门户注销后 --login-once → Portal协议认证成功！→ LOGIN_OK。**
如果日志里出现：

| 日志 | 试什么 |
|---|---|
| `result=0 msg=…校验已失效…` | 把 `account_prefix` 改成 `,1,` 或留空再试 |
| `result=0 msg=…用户名或密码错误…` | 密码错了（程序已暂停 2 小时）；用 `--set-password` 重设 |
| `ACCOUNT_CHECK_FAILED` 等 | 试 `use_base64=1`（部分部署要求 base64） |
| 一直 `PROTOCOL_UNKNOWN` / 空 | 试 `login_style=legacy` |

这些变换参考了两个开源项目：
- [kingrichsound/drcom-alive](https://github.com/kingrichsound/drcom-alive)（MIT）—— 本程序的安全模型来自它：
  低频探测、掉线才登录、DPAPI 存密、一次掉线一次尝试、冷却、**不实现登出**。
- [YifanHere/campus-net-nat-bypass](https://github.com/YifanHere/campus-net-nat-bypass) —— ePortal 4.x 的
  JSONP 登录流程、参数与错误分流参考（README 中说 `,1,` 前缀为普通认证）。

## 做了什么 / 没做什么

已验证：
- 编译：`cargo build --release --target x86_64-pc-windows-gnu`（用 MinGW gcc 链接，无第三方依赖）
- `--status`：外网 OK、`chkstatus result:1`、拿到 uid / v4ip / ss1
- DPAPI 加密保存 + 解密读取（用临时假密码跑通主循环后已删除假密码）
- 在线时不发登录请求，只每 15 分钟测一次 `http://www.msftconnecttest.com/connecttest.txt`
- 启动时设置控制台 UTF-8，中文日志不乱码（日志文件也是 UTF-8）

还没验证：
- **真实密码的登录请求**（需要密码，而且要先让网真的掉一次线才能自然触发；也可以 `--login-once` 在断网时试）
- `--login-once` 在断网时的效果

## 安全边界

- 不做登出；不会主动切换网络 / 重启网卡。
- 判断顺序：外网通 → 什么都不做；外网不通 → 查 `/drcom/chkstatus`；若它说在线（可能是探测误判）→ 本轮不重登；
  只有 chkstatus 也说不在线才发一次登录。
- 每次登录尝试间隔 `cooldown_minutes`（默认 30 分钟）；返回密码错误 / 校验失败后暂停 2 小时，避免连续撞锁号。
- 日志里不打印密码；`--status` 会打印 uid / IP / MAC（门户自己返回的）。
- 明文 HTTP：这个门户本身就是 HTTP，登录传输级别和浏览器手动登录相同。
