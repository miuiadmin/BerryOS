#!/bin/bash
# BerryOS 云桌面常驻服务（launcher 加守护环）：一台常驻设备配一个 LAN 单口网页桌面，端口、口令、
# 数据盘、变量盘都固定——地址不随启动变，存下来的链接一直能用；进程挂在 launchd 下，不随哪个终端
# 或哪个 agent 会话的退出而退出，登录即起、崩了重拉。页面在没有 path= 与 host= 参数时按同源的 /ws 连，
# 所以用哪个地址打开就连回哪个地址。
#
# 用法：cloud-desktop.sh <命令>
#   install --repo <仓> [--image <镜像>]   装进 $BERRY_CLOUD_HOME：berry、页面资产、镜像、数据盘、口令、
#                                          本件、launchd 件；装完即起
#   start                                  经 launchd 起（已装载就只确认在跑——幂等，不换掉在跑的桌面）
#   stop                                   经 launchd 收（设备一并停；数据盘留档，下次起来文件还在）
#   restart                                重起（改了 cloud-desktop.conf 或换了镜像之后用）
#   status                                 设备、页面服务、launchd 件
#   url                                    固定链接
#   run                                    守护环（launchd 的入口，不手工调）
#   uninstall                              收服务、卸 launchd 件（home 不删）
#
# 配置：$BERRY_CLOUD_HOME/cloud-desktop.conf（KEY=VALUE，可全缺省）
#   CLOUD_PORT_WEB=6081          网页桌面端口（页面与 /ws 同口，绑 0.0.0.0）
#   CLOUD_PORT_VNC=5901          VNC 端点（只绑回环，本机 VNC 客户端用）
#   CLOUD_PORT_WS=6082           QEMU 的 websocket 端点（只绑回环，页面服务代理它）
#   CLOUD_PROFILE=desktop        设备形态
#   CLOUD_MEMORY_MIB=256         客机内存
#   CLOUD_DISPLAY=1080x1920@60   客机显示几何（不传则客机退回 800x600、桌面被日志盖）
#   CLOUD_ACCEL=hvf              加速器。缺省 hvf（硬件虚拟化，约 15 秒到桌面）；tcg 下本仓现役镜像在
#                                应用入册后整机停摆（2026-11-27 实测两靴，串口再无输出），别切 tcg。
#                                已知缺陷（与加速器无关，三份镜像同形）：点图标能起应用，窗口不出。
#
# 地址怎么固定：端口写死、页面服务绑 0.0.0.0、口令只在 install 时生成一次。机器的局域网地址由路由器
# 分配、会变，所以给出去的固定链接用主机名（<LocalHostName>.local，mDNS）——要让不认 mDNS 的设备也用
# 一个不变的数字地址，在路由器里给这台机器的 Wi-Fi 网卡做 DHCP 保留。
set -u

say() { printf '%s\n' "$*"; }
die() { printf 'cloud-desktop: %s\n' "$*" >&2; exit 1; }
now() { date '+%F %T'; }

LABEL=dev.berryos.cloud-desktop
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
DOMAIN="gui/$(id -u)"
HOME_DIR=${BERRY_CLOUD_HOME:-$HOME/.berry-cloud}
case "$HOME_DIR" in
  /*) ;;
  *) die "BERRY_CLOUD_HOME 必须是绝对路径：$HOME_DIR" ;;
esac
[ "$HOME_DIR" != "/" ] && [ "$HOME_DIR" != "$HOME" ] || die "BERRY_CLOUD_HOME 不能是根目录或家目录本身：$HOME_DIR"
WEB_PORT=6081
VNC_PORT=5901
WS_PORT=6082
PROFILE=desktop
MEM=256
DISPLAY=1080x1920@60
ACCEL=hvf
# shellcheck disable=SC1091
[ -f "$HOME_DIR/cloud-desktop.conf" ] && . "$HOME_DIR/cloud-desktop.conf"
# 配置文件里写的是 CLOUD_ACCEL（文档键名）；conf 里的赋值会同时覆盖两个
# 名字，source 后取 CLOUD_ACCEL 为准——没写就保留脚本缺省 hvf。两名字一致
# 时行为与旧版相同。
if [ -n "${CLOUD_ACCEL:-}" ]; then ACCEL="$CLOUD_ACCEL"; fi
case "$ACCEL" in hvf|tcg|kvm|whpx) ;; *)
  die "CLOUD_ACCEL 必须是 hvf|tcg|kvm|whpx（当前：$ACCEL）" ;;
esac
export BERRY_CLOUD_HOME="$HOME_DIR" CLOUD_PORT_WEB="$WEB_PORT" CLOUD_PORT_VNC="$VNC_PORT" CLOUD_PORT_WS="$WS_PORT"
export CLOUD_PROFILE="$PROFILE" CLOUD_MEMORY_MIB="$MEM" CLOUD_DISPLAY="$DISPLAY" CLOUD_ACCEL="$ACCEL"
export PATH="/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
BIN="$HOME_DIR/bin/berry"
LOGD="$HOME_DIR/log"
PASS_FILE="$HOME_DIR/vnc.pass"
export BERRY_HOME="$HOME_DIR"
[ -e "$HOME_DIR/bin/bq-cloud" ] && export BERRY_QEMU="$HOME_DIR/bin/bq-cloud"
[ -f "$HOME_DIR/berryos.img" ] && export BERRY_IMAGE="$HOME_DIR/berryos.img"
export BERRY_DATA_DISK="$HOME_DIR/data/$PROFILE.img"
export BERRY_VARS_PERSIST="$HOME_DIR/vars.fd"
mkdir -p "$LOGD" 2>/dev/null

need_install() {
  [ -x "$BIN" ] || die "berry 没装：${BIN}（先跑 install --repo <仓>）"
  command -v python3 >/dev/null 2>&1 || die "缺 python3"
}

# 本 home 里在跑的设备（run 目录的完整路径；清单只给编号，这里补成路径）；没有就输出空。
running_run() {
  local r
  r=$("$BIN" device list --json 2>/dev/null | python3 -c '
import json, sys
try:
    v = json.load(sys.stdin)
except Exception:
    sys.exit(0)
for r in v.get("runs", []):
    if r.get("state") == "running":
        print(r.get("id") or r.get("run") or "")
        break
')
  [ -n "$r" ] || return 0
  [ -d "$BERRY_HOME/run/$r" ] && r="$BERRY_HOME/run/$r"
  printf '%s\n' "$r"
}

# 回环上某端口有没有人在听。
port_open() {
  python3 -c 'import socket, sys
s = socket.socket(); s.settimeout(1.0)
sys.exit(0 if s.connect_ex(("127.0.0.1", int(sys.argv[1]))) == 0 else 1)' "$1"
}

lan_ip() {
  local ifc
  for ifc in $(route -n get default 2>/dev/null | sed -n 's/^ *interface: //p') en0 en1; do
    ipconfig getifaddr "$ifc" 2>/dev/null && return 0
  done
  return 1
}

host_name() { scutil --get LocalHostName 2>/dev/null || hostname -s 2>/dev/null; }

loaded() { launchctl print "$DOMAIN/$LABEL" >/dev/null 2>&1; }

start_device() {
  local out
  [ -f "$BERRY_DATA_DISK" ] || { say "$(now) 数据盘不在：${BERRY_DATA_DISK}（install 时造）" >>"$LOGD/supervisor.log"; return 1; }
  [ -s "$PASS_FILE" ] || { say "$(now) 口令文件不在：$PASS_FILE" >>"$LOGD/supervisor.log"; return 1; }
  out=$("$BIN" device start --profile "$PROFILE" --accel "$ACCEL" --memory "$MEM" --display-mode "$DISPLAY" \
    --keep --restart-on-crash --vnc "127.0.0.1:$VNC_PORT" --vnc-ws "$WS_PORT" \
    --vnc-pass "$(cat "$PASS_FILE")" --json 2>&1) || {
    say "$(now) device start 失败：$(printf '%s' "$out" | head -c 400)" >>"$LOGD/supervisor.log"
    return 1
  }
  printf '%s\n' "$out" | python3 -c 'import json, sys; print(json.load(sys.stdin).get("run", ""))'
}

# 保证有一台按本配置起的设备在跑：在跑的端口对不上就停掉重起；输出它的 run 目录。
ensure_device() {
  local runid listen
  runid=$(running_run)
  if [ -n "$runid" ]; then
    listen=$("$BIN" vnc status --run "$runid" --json 2>/dev/null | python3 -c 'import json, sys
try:
    l = json.load(sys.stdin).get("listen", {})
    print("%s %s" % (l.get("port"), l.get("ws")))
except Exception:
    pass')
    if [ "$listen" = "$VNC_PORT $WS_PORT" ]; then
      printf '%s\n' "$runid"
      return 0
    fi
    say "$(now) 在跑的设备端口是 [${listen}]，按配置 [${VNC_PORT} ${WS_PORT}] 重起" >>"$LOGD/supervisor.log"
    "$BIN" device stop --run "$runid" >/dev/null 2>&1
    sleep 2
  fi
  # 已停的 run 各留一份 256MB 的客机内存镜像，收掉。
  "$BIN" device cleanup --all >/dev/null 2>&1
  start_device
}

boot_marks() {
  local runid=$1
  [ -n "$runid" ] && [ -f "$runid/serial.log" ] || { say "  串口日志还没生成"; return 0; }
  for m in "BerryOS boot" "FB ok" "gui-wmd: up" "gui-inputd: up" "LAUNCH ok" "APP ok n=" "KERNEL PANIC"; do
    printf '  %-16s %s\n' "$m" "$(command grep -a -c "$m" "$runid/serial.log" 2>/dev/null)"
  done
}

cmd_url() {
  local hn ip pw
  need_install
  hn=$(host_name)
  pw=$(cat "$PASS_FILE" 2>/dev/null)
  say "固定链接（主机名形——机器的局域网地址变了也能开；Apple 设备认，Android 认不认 mDNS 看机型）："
  say "  http://${hn}.local:${WEB_PORT}/?autoconnect=true&resize=scale#password=${pw}"
  ip=$(lan_ip)
  if [ -n "$ip" ]; then
    say "当前地址形（路由器哪天换了地址就失效）："
    say "  http://${ip}:${WEB_PORT}/?autoconnect=true&resize=scale#password=${pw}"
  fi
  say "短地址也能开（不自动连；点「连接」、输一次口令）： http://${hn}.local:${WEB_PORT}/"
  say "口令：${pw}"
  say "本机 VNC 客户端： vnc://127.0.0.1:${VNC_PORT}（同一个口令）"
}

cmd_status() {
  local runid
  need_install
  runid=$(running_run)
  if [ -n "$runid" ]; then
    say "设备：在跑（$(basename "$runid")）"
    boot_marks "$runid"
  else
    say "设备：没在跑"
  fi
  if port_open "$WEB_PORT"; then say "页面服务：${WEB_PORT} 在听"; else say "页面服务：没在听"; fi
  if loaded; then say "launchd：${LABEL} 已装载"; else say "launchd：没装载"; fi
}

wait_ready() {
  local i runid
  runid=$(running_run)
  i=0
  while [ "$i" -lt 75 ]; do
    runid=$(running_run)
    [ -n "$runid" ] && port_open "$WEB_PORT" && command grep -aq "LAUNCH ok" "$runid/serial.log" 2>/dev/null && break
    sleep 2
    i=$((i + 1))
  done
  cmd_status
}

cmd_run() {
  local runid webpid rc
  need_install
  webpid=""
  on_term() {
    trap - TERM INT
    [ -n "$webpid" ] && kill "$webpid" 2>/dev/null
    runid=$(running_run)
    [ -n "$runid" ] && "$BIN" device stop --run "$runid" >/dev/null 2>&1
    exit 0
  }
  trap on_term TERM INT
  say "$(now) 守护环起" >>"$LOGD/supervisor.log"
  while :; do
    runid=$(ensure_device) || { say "$(now) 设备没起来，5 秒后再试" >>"$LOGD/supervisor.log"; sleep 5; continue; }
    say "$(now) 设备 ${runid}" >>"$LOGD/supervisor.log"
    "$BIN" vnc web --run "$runid" --lan --port "$WEB_PORT" --no-qr >>"$LOGD/web.log" 2>&1 &
    webpid=$!
    wait "$webpid"
    rc=$?
    webpid=""
    say "$(now) 页面服务退出 rc=${rc}，3 秒后重拉" >>"$LOGD/supervisor.log"
    sleep 3
  done
}

cmd_start() {
  need_install
  [ -f "$PLIST" ] || die "launchd 件不在：${PLIST}（先跑 install）"
  if ! loaded; then
    launchctl bootstrap "$DOMAIN" "$PLIST" 2>>"$LOGD/supervisor.log" || die "launchctl bootstrap 失败，看 $LOGD/supervisor.log"
  fi
  wait_ready
}

cmd_stop() {
  need_install
  local runid
  if loaded; then
    launchctl bootout "$DOMAIN/$LABEL" >/dev/null 2>&1
    sleep 3
  fi
  runid=$(running_run)
  [ -n "$runid" ] && "$BIN" device stop --run "$runid" >/dev/null 2>&1
  "$BIN" device cleanup --all >/dev/null 2>&1
  say "已收：设备停、页面服务停；数据盘与口令留在 $HOME_DIR"
}

cmd_restart() {
  need_install
  [ -f "$PLIST" ] || die "launchd 件不在：${PLIST}（先跑 install）"
  if loaded; then
    launchctl kickstart -k "$DOMAIN/$LABEL" >/dev/null 2>&1 || launchctl bootout "$DOMAIN/$LABEL" >/dev/null 2>&1
  fi
  cmd_start
}

write_plist() {
  mkdir -p "$HOME/Library/LaunchAgents"
  cat >"$PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>${LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>/bin/bash</string>
    <string>${HOME_DIR}/cloud-desktop.sh</string>
    <string>run</string>
  </array>
  <key>WorkingDirectory</key><string>${HOME_DIR}</string>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ThrottleInterval</key><integer>10</integer>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardOutPath</key><string>${LOGD}/launchd.out</string>
  <key>StandardErrorPath</key><string>${LOGD}/launchd.err</string>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin</string>
    <key>LANG</key><string>zh_CN.UTF-8</string>
    <key>BERRY_CLOUD_HOME</key><string>${HOME_DIR}</string>
  </dict>
</dict>
</plist>
EOF
  plutil -lint "$PLIST" >/dev/null || die "launchd 件写坏了：$PLIST"
}

cmd_install() {
  local repo= image= host bin qemu mkfat
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --repo) repo=$2; shift 2 ;;
      --image) image=$2; shift 2 ;;
      *) die "install 不认识的参数：$1" ;;
    esac
  done
  [ -n "$repo" ] || die "install 要 --repo <仓根>（取 berry、页面资产、mkfat 与镜像）"
  command -v python3 >/dev/null 2>&1 || die "缺 python3"
  command -v rustc >/dev/null 2>&1 || die "缺 rustc"
  host=$(rustc -vV | sed -n 's/^host: //p')
  bin="$repo/tools/berry/cargo-target/$host/release/berry"
  [ -x "$bin" ] || die "berry 没构建：${bin}（先在仓里 just berry-build）"
  [ -d "$repo/tools/berry/web/novnc" ] || die "页面资产不在：$repo/tools/berry/web"
  [ -n "$image" ] || image="$repo/out/berryos.img"
  [ -f "$image" ] || die "镜像不在：${image}（先在仓里 just image，或 install --image 指定）"
  qemu=$(command -v qemu-system-aarch64 || say /opt/homebrew/bin/qemu-system-aarch64)
  [ -x "$qemu" ] || die "找不到 qemu-system-aarch64"
  mkdir -p "$HOME_DIR/bin" "$HOME_DIR/data" "$LOGD"
  cp -p "$bin" "$HOME_DIR/bin/berry"
  case "$HOME_DIR" in /*/.berry-cloud|/*/berry-cloud) rm -rf "$HOME_DIR/bin/web" ;; esac
  cp -R "$repo/tools/berry/web" "$HOME_DIR/bin/web"
  cp -p "$image" "$HOME_DIR/berryos.img"
  [ -f "$(dirname "$image")/manifest.txt" ] && cp -p "$(dirname "$image")/manifest.txt" "$HOME_DIR/manifest.txt"
  cp -p "$0" "$HOME_DIR/cloud-desktop.sh"
  chmod 755 "$HOME_DIR/cloud-desktop.sh"
  # 改名的 QEMU：进程名里不带 qemu-system-aarch64，别处的按名击杀哨连坐不到这台常驻设备。
  ln -sfn "$qemu" "$HOME_DIR/bin/bq-cloud"
  if [ ! -s "$PASS_FILE" ]; then
    if [ -s "$HOME/.berry-verify/vnc.pass" ]; then
      cp -p "$HOME/.berry-verify/vnc.pass" "$PASS_FILE"
      say "口令沿用旧云桌面的（~/.berry-verify/vnc.pass）"
    else
      python3 -c 'import secrets, string
print("".join(secrets.choice(string.ascii_lowercase + string.digits) for _ in range(8)))' >"$PASS_FILE"
      say "口令新生成，存 $PASS_FILE"
    fi
  fi
  chmod 600 "$PASS_FILE"
  mkdir -p "$HOME_DIR/data"
  if [ ! -f "$HOME_DIR/data/desktop.img" ] && [ -f "$HOME/.berry-verify/data/desktop.img" ]; then
    cp -p "$HOME/.berry-verify/data/desktop.img" "$HOME_DIR/data/desktop.img"
    say "数据盘沿用旧云桌面的（~/.berry-verify/data/desktop.img）"
  fi
  if [ ! -f "$HOME_DIR/data/$PROFILE.img" ]; then
    mkfat=${MKFAT_BIN:-$repo/tools/mkfat/cargo-target/$host/release/mkfat}
    [ -x "$mkfat" ] || CARGO_TARGET_DIR="$repo/tools/mkfat/cargo-target" cargo build --release \
      --manifest-path "$repo/tools/mkfat/Cargo.toml" --target "$host" >>"$LOGD/install.log" 2>&1
    [ -x "$mkfat" ] || die "mkfat 没构建：$mkfat"
    "$mkfat" "$HOME_DIR/data/$PROFILE.img"
    printf 'BERRYOSVBLK!' | dd of="$HOME_DIR/data/$PROFILE.img" conv=notrunc 2>/dev/null
    say "数据盘新造：$HOME_DIR/data/$PROFILE.img"
  fi
  {
    say "installed $(now)"
    say "repo $(git -C "$repo" rev-parse HEAD 2>/dev/null || echo unknown)"
    say "berry $(shasum -a 256 "$HOME_DIR/bin/berry" | cut -d' ' -f1)"
    say "image $(shasum -a 256 "$HOME_DIR/berryos.img" | cut -d' ' -f1)"
  } >"$HOME_DIR/PROVENANCE"
  write_plist
  say "装好了：${HOME_DIR}（launchd 件 ${PLIST}）"
  cmd_start
}

cmd_uninstall() {
  local runid
  if loaded; then
    launchctl bootout "$DOMAIN/$LABEL" >/dev/null 2>&1
    sleep 2
  fi
  [ -x "$BIN" ] && { runid=$(running_run); [ -n "$runid" ] && "$BIN" device stop --run "$runid" >/dev/null 2>&1; }
  rm -f "$PLIST"
  say "已卸：launchd 件删了，服务停了；$HOME_DIR 没动（要清就自己删）"
}

case "${1:-}" in
  install) shift; cmd_install "$@" ;;
  start) cmd_start ;;
  stop) cmd_stop ;;
  restart) cmd_restart ;;
  status) cmd_status ;;
  url) cmd_url ;;
  run) cmd_run ;;
  uninstall) cmd_uninstall ;;
  *) sed -n '2,36p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac
