//! campus-keepalive — 校园网 Dr.COM 网页认证保活器
//! 设计参考: kingrichsound/drcom-alive (MIT)
//! 纯 std，无第三方 crate；Windows DPAPI 用 FFI。

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// ---------------- Win32 FFI ----------------
#[repr(C)]
struct DataBlob { cb_data: u32, pb_data: *mut u8 }

#[link(name = "crypt32")]
extern "system" {
    fn CryptProtectData(pdata_in: *const DataBlob, sz_data_descr: *const u16, p_optional_entropy: *const DataBlob,
                        pv_reserved: *mut std::ffi::c_void, p_prompt_struct: *mut std::ffi::c_void,
                        dw_flags: u32, pdata_out: *mut DataBlob) -> i32;
    fn CryptUnprotectData(pdata_in: *const DataBlob, pp_sz_data_descr: *mut *mut u16, p_optional_entropy: *const DataBlob,
                          pv_reserved: *mut std::ffi::c_void, p_prompt_struct: *mut std::ffi::c_void,
                          dw_flags: u32, pdata_out: *mut DataBlob) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn LocalFree(hmem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    fn GetLastError() -> u32;
    fn GetStdHandle(n_std_handle: u32) -> *mut std::ffi::c_void;
    fn GetConsoleMode(h_console_handle: *mut std::ffi::c_void, lp_mode: *mut u32) -> i32;
    fn SetConsoleMode(h_console_handle: *mut std::ffi::c_void, dw_mode: u32) -> i32;
    fn GetLocalTime(lp_system_time: *mut WinSystemTime) -> ();
    fn SetConsoleOutputCP(w_code_page_id: u32) -> i32;
    fn SetConsoleCP(w_code_page_id: u32) -> i32;
    fn AllocConsole() -> i32;
    fn GetConsoleWindow() -> *mut std::ffi::c_void;
}
#[link(name = "user32")]
extern "system" {
    fn ShowWindow(hwnd: *mut std::ffi::c_void, n_cmd_show: i32) -> i32;
    fn SetForegroundWindow(hwnd: *mut std::ffi::c_void) -> i32;
}

#[repr(C)]
#[derive(Default)]
struct WinSystemTime { w_year: u16, w_month: u16, w_day_of_week: u16, w_day: u16, w_hour: u16, w_minute: u16, w_second: u16, w_milliseconds: u16 }

fn local_now() -> String {
    let mut st = WinSystemTime::default();
    unsafe { GetLocalTime(&mut st); }
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", st.w_year, st.w_month, st.w_day, st.w_hour, st.w_minute, st.w_second)
}

fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    let in_blob = DataBlob { cb_data: plain.len() as u32, pb_data: plain.as_ptr() as *mut u8 };
    let mut out_blob = DataBlob { cb_data: 0, pb_data: std::ptr::null_mut() };
    let ok = unsafe { CryptProtectData(&in_blob, std::ptr::null(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), 0x1, &mut out_blob) };
    if ok == 0 { return Err(format!("CryptProtectData failed (err={})", unsafe { GetLastError() })); }
    let out = unsafe { std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize).to_vec() };
    unsafe { LocalFree(out_blob.pb_data as *mut std::ffi::c_void); }
    Ok(out)
}

fn dpapi_unprotect(blob: &[u8]) -> Result<Vec<u8>, String> {
    let in_blob = DataBlob { cb_data: blob.len() as u32, pb_data: blob.as_ptr() as *mut u8 };
    let mut out_blob = DataBlob { cb_data: 0, pb_data: std::ptr::null_mut() };
    let ok = unsafe { CryptUnprotectData(&in_blob, std::ptr::null_mut(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), 0x1, &mut out_blob) };
    if ok == 0 { return Err(format!("CryptUnprotectData failed (err={})", unsafe { GetLastError() })); }
    let out = unsafe { std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize).to_vec() };
    unsafe { LocalFree(out_blob.pb_data as *mut std::ffi::c_void); }
    Ok(out)
}

fn read_password_hidden(prompt: &str) -> String {
    print!("{}", prompt);
    let _ = std::io::stdout().flush();
    let handle = unsafe { GetStdHandle((-10i32) as u32) };
    let mut mode: u32 = 0;
    let mut changed = false;
    if unsafe { GetConsoleMode(handle, &mut mode) } != 0 {
        changed = unsafe { SetConsoleMode(handle, mode & !0x4u32) } != 0; // remove ENABLE_ECHO_INPUT
    }
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    if changed { unsafe { SetConsoleMode(handle, mode); } }
    println!();
    line.trim().to_string()
}

// ---------------- 工具 ----------------
fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|x| x.to_path_buf())).unwrap_or_else(|| PathBuf::from("."))
}

fn state_dir() -> PathBuf {
    // 放在工作区的项目目录里：桌面上的 exe 用绝对路径读写这里，桌面不再落任何配置文件
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "\\state"))
}

fn log_line(dir: &PathBuf, msg: &str) {
    let line = format!("[{}] {}", local_now(), msg);
    println!("{}", line);
    let path = dir.join("campus-keepalive.log");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{}", line);
    }
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        let c = b as char;
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~') {
            out.push(c);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn b64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    let mut i = 0;
    while i + 2 < input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | input[i + 2] as u32;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(T[((n >> 6) & 63) as usize] as char);
        out.push(T[(n & 63) as usize] as char);
        i += 3;
    }
    if i < input.len() {
        let rem = input.len() - i;
        let mut n = (input[i] as u32) << 16;
        if rem == 2 { n |= (input[i + 1] as u32) << 8; }
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        if rem == 2 { out.push(T[((n >> 6) & 63) as usize] as char); out.push('='); } else { out.push('='); out.push('='); }
    }
    out
}

// ---------------- 配置 ----------------
#[derive(Clone)]
struct Config {
    portal_ip: String,
    portal_port: u16,
    login_port: u16,
    interval_minutes: u64,
    cooldown_minutes: u64,
    account: String,
    carrier_suffix: String,
    account_prefix: String,
    js_version: String,
    use_base64: bool,
    login_style: String, // jsonp | legacy
}

fn load_config(dir: &PathBuf) -> Config {
    let path = dir.join("config.ini");
    if !path.exists() {
        let default = "\
# campus-keepalive 配置。改完重启程序生效。\n\
# 账号为学号；carrier_suffix 是运营商：@telecom=中国电信，@cmcc=中国移动，@unicom=中国联通。\n\
portal_ip=192.168.40.2\n\
portal_port=80\n\
login_port=801\n\
interval_minutes=15\n\
cooldown_minutes=30\n\
account=2025132753\n\
carrier_suffix=@telecom\n\
account_prefix=,0,\n\
js_version=4.X\n\
use_base64=0\n\
login_style=jsonp\n";
        let _ = fs::write(&path, default);
    }
    let mut m: HashMap<String, String> = HashMap::new();
    if let Ok(text) = fs::read_to_string(&path) {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') { continue; }
            if let Some((k, v)) = line.split_once('=') {
                m.insert(k.trim().to_lowercase(), v.trim().to_string());
            }
        }
    }
    let get = |k: &str, d: &str| m.get(k).cloned().unwrap_or_else(|| d.to_string());
    Config {
        portal_ip: get("portal_ip", "192.168.40.2"),
        portal_port: get("portal_port", "80").parse().unwrap_or(80),
        login_port: get("login_port", "801").parse().unwrap_or(801),
        interval_minutes: get("interval_minutes", "15").parse().unwrap_or(15).max(1),
        cooldown_minutes: get("cooldown_minutes", "30").parse().unwrap_or(30),
        account: get("account", "2025132753"),
        carrier_suffix: get("carrier_suffix", "@telecom"),
        account_prefix: get("account_prefix", ",0,"),
        js_version: get("js_version", "4.X"),
        use_base64: get("use_base64", "0") == "1",
        login_style: get("login_style", "jsonp").to_lowercase(),
    }
}

fn find_bytes(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

fn read_lenient(stream: &mut TcpStream, buf: &mut Vec<u8>) -> Result<(), String> {
    let mut tmp = [0u8; 8192];
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if let Some(p) = find_bytes(buf, b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..p]).to_lowercase();
                    let mut cl: Option<usize> = None;
                    for l in head.lines() {
                        if l.starts_with("content-length:") {
                            cl = l.split(':').nth(1).and_then(|v| v.trim().parse().ok());
                        }
                    }
                    if let Some(n) = cl { if buf.len() >= p + 4 + n { break; } }
                }
            }
            Err(_) => { if buf.is_empty() { return Err("read timeout".into()); } break; }
        }
    }
    Ok(())
}
// ---------------- HTTP ----------------
struct Resp { status: u16, body: String }

fn http_get(ip: &str, port: u16, path: &str, host_header: &str, timeout: Duration) -> Result<Resp, String> {
    let addr: SocketAddr = format!("{}:{}", ip, port).parse().map_err(|_| "bad address".to_string())?;
    let mut stream = TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("connect: {}", e))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36\r\nAccept: */*\r\nConnection: close\r\n\r\n",
        path, host_header);
    stream.write_all(req.as_bytes()).map_err(|e| format!("write: {}", e))?;
    let mut buf = Vec::new();
    read_lenient(&mut stream, &mut buf).map_err(|e| format!("read: {}", e))?;
    parse_http(&buf)
}

fn parse_http(buf: &[u8]) -> Result<Resp, String> {
    let text = String::from_utf8_lossy(buf);
    let (head, body) = text.split_once("\r\n\r\n").ok_or("no header separator")?;
    let mut lines = head.lines();
    let status_line = lines.next().unwrap_or("");
    let status = status_line.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let chunked = head.to_lowercase().contains("transfer-encoding: chunked");
    let body = if chunked { decode_chunked(body) } else { body.to_string() };
    Ok(Resp { status, body })
}

fn decode_chunked(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some((len_line, tail)) = rest.split_once("\r\n") {
        let len = usize::from_str_radix(len_line.trim().split(';').next().unwrap_or(""), 16).unwrap_or(0);
        if len == 0 { break; }
        if tail.len() < len { out.push_str(tail); break; }
        out.push_str(&tail[..len]);
        rest = if tail.len() >= len + 2 { &tail[len + 2..] } else { "" };
    }
    out
}

fn http_post(ip: &str, port: u16, path: &str, host_header: &str, content_type: &str, body: &str, timeout: Duration) -> Result<Resp, String> {
    let addr: SocketAddr = format!("{}:{}", ip, port).parse().map_err(|_| "bad address".to_string())?;
    let mut stream = TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("connect: {}", e))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let req = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36\r\nAccept: */*\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        path, host_header, content_type, body.len(), body);
    stream.write_all(req.as_bytes()).map_err(|e| format!("write: {}", e))?;
    let mut buf = Vec::new();
    read_lenient(&mut stream, &mut buf).map_err(|e| format!("read: {}", e))?;
    parse_http(&buf)
}

fn internet_ok() -> bool {
    let target = ("www.msftconnecttest.com", 80u16);
    let addrs = match target.to_socket_addrs() { Ok(a) => a.collect::<Vec<_>>(), Err(_) => return false };
    if addrs.is_empty() { return false; }
    let ip = addrs[0].ip().to_string();
    let timeout = Duration::from_secs(5);
    match http_get(&ip, 80, "/connecttest.txt", "www.msftconnecttest.com", timeout) {
        Ok(r) => r.status == 200 && r.body.trim() == "Microsoft Connect Test",
        Err(_) => false,
    }
}

fn chkstatus(ip: &str, port: u16) -> Option<String> {
    let host = if port == 80 { ip.to_string() } else { format!("{}:{}", ip, port) };
    match http_get(ip, port, "/drcom/chkstatus?callback=dr1002", &host, Duration::from_secs(6)) {
        Ok(r) if r.status == 200 => Some(r.body),
        Ok(r) => { eprintln!("chkstatus HTTP {}: {}", r.status, r.body.chars().take(120).collect::<String>()); None }
        Err(e) => { eprintln!("chkstatus err: {}", e); None }
    }
}

fn chk_is_online(body: &str) -> bool { body.contains("\"result\":1") || body.contains("\"result\": 1") }

fn extract_json_str(body: &str, key: &str) -> Option<String> {
    let pat = format!("\"{}\":\"", key);
    let i = body.find(&pat)? + pat.len();
    let rest = &body[i..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn local_ip_for(ip: &str, port: u16) -> String {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect(format!("{}:{}", ip, port)).is_ok() {
            if let Ok(local) = sock.local_addr() { return local.ip().to_string(); }
        }
    }
    String::new()
}

// ---------------- 登录 ----------------
fn jsonp_result(body: &str) -> (i32, String, String) {
    let result = extract_json_num(body, "result").unwrap_or(-1);
    let msg = extract_json_str(body, "msg").unwrap_or_default();
    let ret = extract_json_num(body, "ret_code").map(|x| x.to_string()).unwrap_or_default();
    (result, msg, ret)
}

fn extract_json_num(body: &str, key: &str) -> Option<i32> {
    let pat = format!("\"{}\":", key);
    let i = body.find(&pat)? + pat.len();
    let rest = body[i..].trim_start();
    let s: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
    s.parse().ok()
}

fn do_login(cfg: &Config, password: &str, dir: &PathBuf) -> String {
    let ip = local_ip_for(&cfg.portal_ip, cfg.login_port);
    if ip.is_empty() { return "NO_LOCAL_IP".to_string(); }
    let host = format!("{}:{}", cfg.portal_ip, cfg.login_port);
    let mut full_account = format!("{}{}", cfg.account_prefix, cfg.account);
    if !cfg.account.contains('@') && !cfg.carrier_suffix.is_empty() {
        full_account.push_str(&cfg.carrier_suffix);
    }
    if cfg.login_style == "legacy" {
        let mut fields: Vec<(&str, String)> = vec![
            ("DDDDD", full_account.clone()),
            ("upass", password.to_string()),
            ("R1", "0".into()), ("R2", "0".into()), ("R3", "0".into()), ("R6", "0".into()),
            ("para", "00".into()), ("0MKKey", "123456".into()), ("buttonClicked", "".into()),
            ("redirect_url", "".into()), ("err_flag", "".into()), ("username", "".into()),
            ("password", "".into()), ("user", "".into()), ("cmd", "".into()), ("Login", "".into()),
            ("v6ip", "".into()),
        ];
        let body = fields.drain(..).map(|(k, v)| format!("{}={}", url_encode(k), url_encode(&v))).collect::<Vec<_>>().join("&");
        match http_post(&cfg.portal_ip, cfg.login_port, "/eportal/?c=ACSetting&a=Login&url=drappall", &host, "application/x-www-form-urlencoded", &body, Duration::from_secs(10)) {
            Ok(r) => {
                let ok = r.body.contains("Dr.COMWebLoginID_3.htm") || r.body.contains("登录成功") || r.body.contains("认证成功");
                if ok { "LOGIN_OK".into() } else { log_line(dir, &format!("legacy 登录返回 status={} 长度={}（响应前 120 字：{}）", r.status, r.body.len(), r.body.chars().take(120).collect::<String>().replace('\n', " "))); "LEGACY_UNKNOWN".into() }
            }
            Err(e) => { log_line(dir, &format!("legacy 登录请求失败: {}", e)); "TRANSPORT_ERROR".into() }
        }
    } else {
        let ua = if cfg.use_base64 { b64(full_account.as_bytes()) } else { full_account.clone() };
        let pw = if cfg.use_base64 { b64(password.as_bytes()) } else { password.to_string() };
        let mut params: Vec<(&str, String)> = vec![
            ("callback", "dr1003".into()), ("login_method", "1".into()),
            ("user_account", ua), ("user_password", pw), ("wlan_user_ip", ip.clone()),
            ("wlan_user_ipv6", "".into()), ("wlan_user_mac", "000000000000".into()),
            ("wlan_ac_ip", "".into()), ("wlan_ac_name", "".into()), ("authex_enable", "".into()),
            ("jsVersion", cfg.js_version.clone()), ("terminal_type", "1".into()), ("lang", "zh-cn".into()),
        ];
        if cfg.use_base64 { params.push(("is_base64encode", "1".into())); }
        let query = params.iter().map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v))).collect::<Vec<_>>().join("&");
        let path = format!("/eportal/portal/login?{}", query);
        match http_get(&cfg.portal_ip, cfg.login_port, &path, &host, Duration::from_secs(10)) {
            Ok(r) => {
                let (result, msg, ret) = jsonp_result(&r.body);
                log_line(dir, &format!("登录返回 result={} ret_code={} msg={}", result, ret, msg.chars().take(60).collect::<String>()));
                if result == 1 || msg.contains("已在线") || msg.contains("成功") && !msg.contains("失败") { "LOGIN_OK".into() }
                else if msg.contains("密码") || msg.contains("账号不存在") || msg.contains("用户名") { "BAD_CREDENTIALS".into() }
                else if msg.contains("校验") || msg.contains("校验已失效") { "ACCOUNT_CHECK_FAILED".into() }
                else if msg.contains("146") || msg.contains("网络故障") { "LOCKED_146".into() }
                else { format!("RESULT_{}", result) }
            }
            Err(e) => { log_line(dir, &format!("登录请求失败: {}", e)); "TRANSPORT_ERROR".into() }
        }
    }
}

// ---------------- 主流程 ----------------
fn main() {
    unsafe {
        // 跟之前的节拍器一样：确保无论从哪儿启动，控制台窗口都出现并回到前台
        if GetConsoleWindow().is_null() { AllocConsole(); }
        let hwnd = GetConsoleWindow();
        if !hwnd.is_null() {
            ShowWindow(hwnd, 5);        // SW_SHOW
            SetForegroundWindow(hwnd);
        }
        SetConsoleOutputCP(65001);
        SetConsoleCP(65001);
    }
    let dir = state_dir();
    let _ = fs::create_dir_all(&dir);
    // 兼容旧版：之前把 config.ini / password.dpapi / log 放在 exe 旁边（桌面），新目录没有就搬过来
    let old_dir = exe_dir();
    for name in ["config.ini", "password.dpapi", "campus-keepalive.log"] {
        let src = old_dir.join(name);
        let dst = dir.join(name);
        if src != dst && src.exists() && !dst.exists() {
            let _ = fs::rename(&src, &dst);
        }
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args.first().map(|s| s.as_str()).unwrap_or("run");
    let cfg = load_config(&dir);

    if mode == "--help" || mode == "-h" {
        println!("campus-keepalive\n  --status       只读查看外网/门户状态\n  --login-once   立即执行一次检查+登录(若掉线)\n  --set-password 重设密码(DPAPI 保存)\n  (无参数)       常驻保活");
        return;
    }

    if mode == "--set-password" {
        let pw = read_password_hidden("输入校园网密码（不回显）: ");
        match dpapi_protect(pw.as_bytes()) {
            Ok(blob) => {
                let pp = dir.join("password.dpapi");
                match fs::write(&pp, &blob) {
                    Ok(_) => println!("密码已用 Windows DPAPI 加密保存: {}", pp.display()),
                    Err(e) => println!("写入 {} 失败: {}", pp.display(), e),
                }
            }
            Err(e) => println!("保存失败: {}", e),
        }
        return;
    }

    let pw_path = dir.join("password.dpapi");
    let password = if mode == "--status" { String::new() } else if pw_path.exists() {
        match fs::read(&pw_path).map_err(|e| e.to_string()).and_then(|b| dpapi_unprotect(&b)).and_then(|b| String::from_utf8(b).map_err(|e| e.to_string())) {
            Ok(p) => p,
            Err(e) => { println!("读取密码失败: {}", e); return; }
        }
    } else {
        println!("首次运行：需要保存校园网密码（DPAPI 加密，仅本机可读）。");
        let pw = read_password_hidden("输入校园网密码（不回显）: ");
        if pw.is_empty() { println!("未输入密码。"); return; }
        match dpapi_protect(pw.as_bytes()) {
            Ok(blob) => { let _ = fs::write(&pw_path, blob); }
            Err(e) => { println!("保存失败: {}", e); return; }
        }
        pw
    };

    if mode == "--status" {
        println!("外网连接: {}", if internet_ok() { "OK" } else { "DOWN" });
        match chkstatus(&cfg.portal_ip, cfg.portal_port) {
            Some(b) => {
                println!("门户 chkstatus result: {:?}", extract_json_num(&b, "result"));
                println!("uid: {}", extract_json_str(&b, "uid").unwrap_or_default());
                println!("v4ip: {}", extract_json_str(&b, "v4ip").unwrap_or_default());
                println!("ss1(mac): {}", extract_json_str(&b, "ss1").unwrap_or_default());
            }
            None => println!("门户 chkstatus 不可达"),
        }
        return;
    }

    let mut last_attempt: Option<SystemTime> = None;
    if mode == "--login-once" { /* same check below once */ }

    log_line(&dir, &format!("启动保活：间隔 {} 分钟，portal {}:{}，样式 {}", cfg.interval_minutes, cfg.portal_ip, cfg.login_port, cfg.login_style));
    loop {
        let online = internet_ok();
        if online {
            log_line(&dir, "外网正常");
        } else {
            log_line(&dir, "外网不通，检查门户状态…");
            let status_body = chkstatus(&cfg.portal_ip, cfg.portal_port);
            if let Some(b) = &status_body {
                if chk_is_online(b) {
                    log_line(&dir, "chkstatus 显示已在线（可能只是探测失败），本轮不重登");
                    if mode == "--login-once" { break; }
                    sleep_minutes(cfg.interval_minutes);
                    continue;
                }
            }
            let now = SystemTime::now();
            let cooldown = Duration::from_secs(cfg.cooldown_minutes * 60);
            let allowed = match last_attempt { None => true, Some(t) => now.duration_since(t).map(|d| d >= cooldown).unwrap_or(true) };
            if !allowed {
                log_line(&dir, "处于登录冷却期，本轮跳过");
            } else {
                last_attempt = Some(now);
                let outcome = do_login(&cfg, &password, &dir);
                log_line(&dir, &format!("登录结果: {}", outcome));
                if outcome == "LOGIN_OK" {
                    std::thread::sleep(Duration::from_secs(3));
                    for i in 0..3 {
                        if internet_ok() { log_line(&dir, "恢复成功，外网正常"); break; }
                        if i < 2 { std::thread::sleep(Duration::from_secs(2)); }
                    }
                } else if outcome == "BAD_CREDENTIALS" || outcome == "ACCOUNT_CHECK_FAILED" {
                    log_line(&dir, "凭据/账号前缀校验失败：为避免锁号，暂停 2 小时后再试。如持续失败请改 config.ini 的 account_prefix / use_base64。");
                    last_attempt = Some(SystemTime::now() + Duration::from_secs(7200));
                }
            }
        }
        if mode == "--login-once" { break; }
        sleep_minutes(cfg.interval_minutes);
    }
}

fn sleep_minutes(minutes: u64) {
    let secs = minutes * 60;
    let mut left = secs;
    while left > 0 {
        let chunk = left.min(10);
        std::thread::sleep(Duration::from_secs(chunk));
        left -= chunk;
    }
}

// suppress unused warning
#[allow(dead_code)]
fn _unused() { let _ = UNIX_EPOCH; }
