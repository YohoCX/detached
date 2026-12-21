// Uses PR_SET_CHILD_SUBREAPER via python3 on Linux/WSL; falls back to POSIX sh polling otherwise.
pub(crate) const WSL_LEASH: &str = r#"if [ "$(uname -s)" = Linux ] && command -v python3 >/dev/null 2>&1 && python3 -c 'import ctypes,sys;l=ctypes.CDLL(None);l.prctl.argtypes=[ctypes.c_int,ctypes.c_ulong,ctypes.c_ulong,ctypes.c_ulong,ctypes.c_ulong];l.prctl.restype=ctypes.c_int;sys.exit(0 if sys.version_info>=(3,7) and l.prctl(36,1,0,0,0)==0 else 1)' 2>/dev/null; then
exec python3 -c 'import ctypes, os, select, signal, subprocess, sys, time
ppid = int(sys.argv[1])
libc = ctypes.CDLL(None, use_errno=True)
libc.prctl.argtypes = [ctypes.c_int, ctypes.c_ulong, ctypes.c_ulong, ctypes.c_ulong, ctypes.c_ulong]
libc.prctl.restype = ctypes.c_int
if libc.prctl(36, 1, 0, 0, 0) != 0:
    sys.exit(127)
r_fd, w_fd = os.pipe()
for fd in (r_fd, w_fd):
    os.set_blocking(fd, False)
    os.set_inheritable(fd, False)
gone = [False]
def on_hup(_s, _f):
    gone[0] = True
def on_chld(_s, _f):
    pass
signal.signal(signal.SIGHUP, on_hup)
signal.signal(signal.SIGCHLD, on_chld)
signal.set_wakeup_fd(w_fd, warn_on_full_buffer=False)
libc.prctl(1, signal.SIGHUP, 0, 0, 0)
def stat_of(pid):
    try:
        with open(f"/proc/{pid}/stat", "rb") as f:
            data = f.read()
    except OSError:
        return None
    i = data.rfind(b")")
    if i < 0:
        return None
    parts = data[i + 1:].split()
    if len(parts) < 20 or parts[0] in (b"Z", b"X"):
        return None
    return (int(parts[1]), int(parts[19]))
me = os.getpid()
my_stat = stat_of(me)
if my_stat is None:
    sys.exit(127)
my_start = my_stat[1]
if gone[0] or os.getppid() != ppid:
    sys.exit(1)
try:
    proc = subprocess.Popen(sys.argv[2:], start_new_session=True)
except OSError as e:
    print(e, file=sys.stderr)
    sys.exit(127)
agent = proc.pid
def descendants():
    children = {}
    starts = {me: my_start}
    try:
        names = os.listdir("/proc")
    except OSError:
        return []
    for name in names:
        if not name.isdigit():
            continue
        pid = int(name)
        info = stat_of(pid)
        if info is None:
            continue
        starts[pid] = info[1]
        children.setdefault(info[0], []).append(pid)
    out = []
    stack = [(me, my_start)]
    seen = {me}
    while stack:
        p, pst = stack.pop()
        for c in children.get(p, ()):
            if c in seen:
                continue
            cst = starts.get(c)
            if cst is not None and cst >= pst:
                seen.add(c)
                out.append((c, cst))
                stack.append((c, cst))
    return out
def send_sig(pid, start, sig):
    fd = None
    if hasattr(os, "pidfd_open") and hasattr(signal, "pidfd_send_signal"):
        try:
            fd = os.pidfd_open(pid, 0)
        except OSError:
            fd = None
    try:
        info = stat_of(pid)
        if info is None or info[1] != start:
            return
        if fd is not None:
            signal.pidfd_send_signal(fd, sig)
        else:
            os.kill(pid, sig)
    except OSError:
        pass
    finally:
        if fd is not None:
            os.close(fd)
status = None
term_at = None
signalled = set()
while True:
    no_children = False
    while True:
        try:
            pid, raw = os.waitpid(-1, os.WNOHANG)
        except ChildProcessError:
            no_children = True
            break
        if pid == 0:
            break
        if pid == agent:
            status = raw
            proc.returncode = 0
    now = time.monotonic()
    if status is not None or gone[0] or os.getppid() != ppid:
        if term_at is None:
            term_at = now
    if term_at is not None:
        force = now >= term_at + 5.0
        owned = descendants()
        for item in owned:
            if force or item not in signalled:
                signalled.add(item)
                send_sig(item[0], item[1], signal.SIGKILL if force else signal.SIGTERM)
        if no_children and not owned and status is not None:
            break
    try:
        ready, _, _ = select.select([r_fd], [], [], 0.1)
    except InterruptedError:
        ready = []
    if ready:
        try:
            while os.read(r_fd, 64):
                pass
        except BlockingIOError:
            pass
if os.WIFSIGNALED(status):
    sig = os.WTERMSIG(status)
    signal.signal(sig, signal.SIG_DFL)
    os.kill(me, sig)
sys.exit(os.WEXITSTATUS(status) if os.WIFEXITED(status) else 1)' "$PPID" "$@"
fi
trap gone=1 HUP
exec 3<&0; setsid "$@" <&3 3<&- & exec 3<&-
pid=$!
walk() {
    rows=$(ps -A -o pid=,ppid=,pgid= 2>/dev/null) || return
    printf '%s\n' "$rows" | SNAPSHOT="$1" awk -v root="$pid" '
        NF == 3 {
            children[$2] = children[$2] " " $1
            if ($3 == root) group[$1] = 1
        }
        function tree(pid, list, n, i) {
            if (seen[pid]++) return
            if (pid != root && !(pid in group)) print pid
            n = split(children[pid], list)
            for (i = 1; i <= n; i++) tree(list[i])
        }
        END {
            tree(root)
            for (pid in group) tree(pid)
            n = split(ENVIRON["SNAPSHOT"], seeds)
            for (i = 1; i <= n; i++) tree(seeds[i])
        }'
}
snapshot=
while [ -z "$gone" ] && kill -0 "$PPID" 2>/dev/null; do
    kill -0 "$pid" 2>/dev/null || break
    if current=$(walk); then
        kill -0 "$pid" 2>/dev/null || { snapshot="$snapshot $current"; break; }
        snapshot=$current
    fi
    sleep 1
done
pids=$(printf '%s\n' $snapshot $(walk "$snapshot") | awk 'NF && !seen[$0]++')
kill -TERM "-$pid" 2>/dev/null || pids="$pid $pids"
[ -z "$pids" ] || kill -TERM $pids 2>/dev/null
pids="-$pid $pids"
for remaining in 5 4 3 2 1 0; do
    survivors=
    for child in $pids; do
        kill -0 "$child" 2>/dev/null && survivors="$survivors $child"
    done
    pids=$survivors
    [ -n "$pids" ] || break
    if [ "$remaining" -eq 0 ]; then
        kill -KILL $pids 2>/dev/null
        break
    fi
    sleep 1
done
wait "$pid""#;

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::WSL_LEASH;

    #[test]
    fn parent_death_during_probe_exits_without_spawning_cli() {
        let leash = format!(
            "python3() {{\n    echo probing\n    read -r _\n    command python3 \"$@\"\n}}\n{WSL_LEASH}"
        );
        let mut host = Command::new("/bin/sh")
            .args([
                "-c",
                "exec 3<&0; \"$@\" <&3 3<&- & exec 3<&-; wait \"$!\"",
                "host",
                "/bin/sh",
                "-c",
                &leash,
                "leash",
                "/bin/sh",
                "-c",
                "echo spawned",
                "cli",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = host.stdin.take().unwrap();
        let stdout = BufReader::new(host.stdout.take().unwrap());
        let (send, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in stdout.lines() {
                if send.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        let deadline = Instant::now() + crate::testutil::scaled(Duration::from_secs(15));
        let next = || lines.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        assert_eq!(next().unwrap(), "probing");
        host.kill().unwrap();
        host.wait().unwrap();
        drop(stdin);
        assert_eq!(next(), Err(mpsc::RecvTimeoutError::Disconnected));
    }
}
