//! Shell integration: `earwig shell-init zsh|bash` prints code that lets
//! a shell follow the shared proxy ([`super::shared`]).
//!
//! The code defines `earwig-proxy on|off|status` (per shell; off by
//! default, on with `--default-on`, which is what the block
//! [`super::rc`] installs uses, so the shared proxy is one toggle for every
//! shell) and a prompt hook (zsh: `add-zsh-hook precmd` and `preexec`;
//! bash: `PROMPT_COMMAND`). In a shell that is on, the hook reads the
//! state file with shell builtins (no subprocess), validates every value
//! (loopback `IP:port`, absolute paths of plain characters that exist, a
//! file owned by the user and not a symlink, the owner alive per
//! `kill -0`, and once per new proxy that its port accepts), and then
//! exports the proxy and CA variables ([`super::ENV_SPEC`], the same list
//! `earwig run --proxy` uses) plus `EARWIG_PROXY_ACTIVE=1` for prompts.
//! When the proxy stops, or its file is stale or invalid, or on
//! `earwig-proxy off`, the variables go back exactly as they were (set,
//! empty, unset, exported or not); one the user changed in the meantime is
//! left as they set it. Nothing read from the file is evaluated.
//!
//! A shell started from one that follows the proxy (a nested shell, a
//! tmux server) inherits the variables; it follows too, so they go away
//! when the proxy stops, and restores the parent's exported originals.

use std::path::{Path, PathBuf};

use super::{ENV_SPEC, EnvValue, shared};

/// The per-shell command the code defines.
pub const COMMAND: &str = "earwig-proxy";
/// The hook function (call it to apply the current state now).
pub const HOOK: &str = "_earwig_precmd";
/// Set to `1` while earwig's variables are exported, for prompts.
pub const ACTIVE_VAR: &str = "EARWIG_PROXY_ACTIVE";

/// A shell `earwig shell-init` supports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Shell {
    Zsh,
    Bash,
}

impl Shell {
    /// `zsh` or `bash`, also as a path (`/bin/zsh`, the `$SHELL` form).
    pub fn parse(name: &str) -> Option<Shell> {
        match Path::new(name.trim()).file_name()?.to_str()? {
            "zsh" | "-zsh" => Some(Shell::Zsh),
            "bash" | "-bash" => Some(Shell::Bash),
            _ => None,
        }
    }

    /// The user's login shell (`$SHELL`), when it is one earwig supports.
    pub fn from_env() -> Option<Shell> {
        Shell::parse(&std::env::var("SHELL").ok()?)
    }

    pub fn name(self) -> &'static str {
        match self {
            Shell::Zsh => "zsh",
            Shell::Bash => "bash",
        }
    }

    /// Where the setup line goes.
    pub fn rc_file(self) -> &'static str {
        match self {
            Shell::Zsh => "~/.zshrc",
            Shell::Bash => "~/.bashrc",
        }
    }
}

/// How to generate the code.
#[derive(Clone, Debug, Default)]
pub struct ShellInitOptions {
    /// Every new shell follows the proxy without `earwig-proxy on`. Then
    /// every command in every such shell (git, aws, ...) is decrypted
    /// whenever the shared proxy runs.
    pub default_on: bool,
    /// The state directory shells read when `$EARWIG_STATE_DIR` is not
    /// set; `None` uses [`shared::state_dir`] now.
    pub state_dir: Option<PathBuf>,
    /// How the setup line names earwig (`earwig`, or a path); `None`
    /// means `earwig`.
    pub earwig: Option<String>,
}

/// Single-quote `s` for zsh and bash.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The line to add to the shell's rc file: `eval "$(earwig shell-init
/// zsh)"`. `earwig` is the command (quoted when it is not plain).
pub fn setup_line(shell: Shell, earwig: &str) -> String {
    let plain = !earwig.is_empty()
        && earwig
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._/+-".contains(c));
    let cmd = if plain {
        earwig.to_string()
    } else {
        quote(earwig)
    };
    format!("eval \"$({cmd} shell-init {})\"", shell.name())
}

/// The `case` arms mapping each variable to earwig's value for it, from
/// [`ENV_SPEC`]: `$2` is the proxy URL, `$3` the CA, `$4` the bundle.
fn value_cases() -> String {
    let mut arms: Vec<(String, Vec<&str>)> = Vec::new();
    for (name, v) in ENV_SPEC {
        let rhs = match v {
            EnvValue::ProxyUrl => "$2".to_string(),
            EnvValue::NoProxy => quote(super::NO_PROXY_VALUE),
            EnvValue::CaBundle => "$4".to_string(),
            EnvValue::CaCert => "$3".to_string(),
            EnvValue::Fixed(f) => quote(f),
        };
        match arms.iter_mut().find(|(r, _)| *r == rhs) {
            Some((_, names)) => names.push(name),
            None => arms.push((rhs, vec![name])),
        }
    }
    arms.iter()
        .map(|(rhs, names)| format!("    {}) REPLY={rhs} ;;\n", names.join("|")))
        .collect()
}

/// The code for `shell`; `eval` it in the shell's rc file.
pub fn shell_init(shell: Shell, opts: &ShellInitOptions) -> String {
    let dir = opts.state_dir.clone().unwrap_or_else(shared::state_dir);
    let names: Vec<&str> = ENV_SPEC.iter().map(|(n, _)| *n).collect();
    let template = match shell {
        Shell::Zsh => ZSH,
        Shell::Bash => BASH,
    };
    let earwig = opts.earwig.as_deref().unwrap_or("earwig");
    template
        .replace("@VERSION@", env!("CARGO_PKG_VERSION"))
        .replace("@SETUP@", &setup_line(shell, earwig))
        .replace("@RC@", shell.rc_file())
        .replace(
            "@DEFAULT_NOTE@",
            if opts.default_on {
                "ON in every new shell (--default-on, as installed): every command in such a\n# shell is decrypted whenever the shared proxy runs"
            } else {
                "off in every new shell"
            },
        )
        .replace("@STATE_FILE@", shared::STATE_FILE)
        .replace("@NAMES@", &names.join(" "))
        .replace("@VALUE_CASES@", &value_cases())
        .replace("@DEFAULT_ON@", if opts.default_on { "1" } else { "0" })
        // Last: a path may contain anything.
        .replace("@STATE_DIR@", &quote(&dir.to_string_lossy()))
}

const ZSH: &str = r#"# earwig shell integration for zsh (earwig @VERSION@, `earwig shell-init zsh`).
# Installed by `earwig install --shell-only` (a marked block in @RC@), or by
# hand: @SETUP@
# While earwig's shared proxy runs ("HTTPS proxy for my shells" in the earwig
# window, or `earwig proxy on`), a shell that follows it sends the commands it
# starts through it (decrypting their HTTPS); when it stops, the variables go
# back at the next prompt. Per shell: `earwig-proxy on|off|status`.
# Following is @DEFAULT_NOTE@.
# The state file is read as data and validated; nothing in it is evaluated.

typeset -g _earwig_state_default=@STATE_DIR@
typeset -ga _earwig_names
_earwig_names=(@NAMES@)

# earwig's value for variable $1, given proxy URL $2, CA $3, bundle $4.
_earwig_value() {
  case $1 in
@VALUE_CASES@    *) REPLY= ;;
  esac
}

_earwig_path_ok() {
  emulate -L zsh
  setopt extended_glob
  [[ $1 == /[[:alnum:]\ ._/+@,:%=-]# ]]
}

# Does something accept connections on $1 (IP:port)? Without zsh/net/tcp,
# the owner pid check alone decides.
_earwig_port_open() {
  emulate -L zsh
  local host=${1%:*} port=${1##*:} REPLY
  host=${host#\[}
  host=${host%\]}
  zmodload -F zsh/net/tcp b:ztcp 2>/dev/null || return 0
  ztcp $host $port 2>/dev/null || return 1
  ztcp -c $REPLY 2>/dev/null
  return 0
}

# Read and check the state file. 0: a live proxy, in _earwig_s_*;
# 1: no file; 2: not valid (ignored); 3: stale (ignored).
_earwig_read_state() {
  emulate -L zsh
  local f="${EARWIG_STATE_DIR:-$_earwig_state_default}/@STATE_FILE@"
  [[ -e $f || -L $f ]] || return 1
  [[ -f $f && ! -L $f && -O $f && -r $f ]] || return 2
  local line k v schema= addr= pid= ca= bundle= started=
  integer n=0
  while IFS= read -r line || [[ -n $line ]]; do
    (( ++n > 64 )) && return 2
    [[ -z $line || $line == '#'* ]] && continue
    [[ $line == *=* ]] || return 2
    k=${line%%=*}
    v=${line#*=}
    case $k in
      schema) schema=$v ;;
      address) addr=$v ;;
      pid) pid=$v ;;
      ca_cert) ca=$v ;;
      ca_bundle) bundle=$v ;;
      started_ms) started=$v ;;
    esac
  done < $f
  [[ $schema == 1 ]] || return 2
  [[ $addr == 127.<0-255>.<0-255>.<0-255>:<1-65535> || $addr == '[::1]:'<1-65535> ]] || return 2
  [[ $pid == <2-4194304> && $started == <-> ]] || return 2
  _earwig_path_ok $ca && _earwig_path_ok $bundle || return 2
  kill -0 $pid 2>/dev/null || return 3
  [[ -f $ca && -f $bundle ]] || return 3
  if [[ "$addr $pid $started" != "${_earwig_checked-}" ]]; then
    _earwig_port_open $addr || return 3
    typeset -g _earwig_checked="$addr $pid $started"
  fi
  typeset -g _earwig_s_addr=$addr _earwig_s_pid=$pid _earwig_s_ca=$ca _earwig_s_bundle=$bundle
  return 0
}

# Save the variables (first time only) and export earwig's.
_earwig_apply() {
  emulate -L zsh
  local n o REPLY url="http://$_earwig_s_addr"
  if (( ! _earwig_active )); then
    typeset -g _EARWIG_SAVED=' '
    typeset -gx _EARWIG_SAVEDX=' '
    for n in $_earwig_names; do
      (( ${+parameters[$n]} )) || continue
      [[ ${parameters[$n]} == scalar* ]] || continue
      _EARWIG_SAVED+="$n "
      o=_EARWIG_O_$n
      if [[ ${parameters[$n]} == *-export* ]]; then
        _EARWIG_SAVEDX+="$n "
        export "$o=${(P)n}"
      else
        typeset -g "$o=${(P)n}"
      fi
    done
    _earwig_active=1
  fi
  for n in $_earwig_names; do
    _earwig_value $n $url $_earwig_s_ca $_earwig_s_bundle
    export "$n=$REPLY"
  done
  export _EARWIG_A_URL=$url _EARWIG_A_CA=$_earwig_s_ca _EARWIG_A_BUNDLE=$_earwig_s_bundle
  export EARWIG_PROXY_ACTIVE=1
}

# Put back what earwig replaced; leave alone what the user changed since.
_earwig_restore() {
  emulate -L zsh
  local n o REPLY
  for n in $_earwig_names; do
    o=_EARWIG_O_$n
    _earwig_value $n "${_EARWIG_A_URL-}" "${_EARWIG_A_CA-}" "${_EARWIG_A_BUNDLE-}"
    if (( ${+parameters[$n]} )) && [[ ${(P)n} == "$REPLY" ]]; then
      if [[ ${_EARWIG_SAVED-} == *" $n "* ]]; then
        if [[ ${_EARWIG_SAVEDX-} == *" $n "* ]]; then
          export "$n=${(P)o}"
        else
          typeset -g +x $n
          typeset -g "$n=${(P)o}"
        fi
      else
        unset $n
      fi
    fi
    unset $o
  done
  unset _EARWIG_SAVED _EARWIG_SAVEDX _EARWIG_A_URL _EARWIG_A_CA _EARWIG_A_BUNDLE EARWIG_PROXY_ACTIVE
  _earwig_active=0
}

_earwig_precmd() {
  local _earwig_rc=$?
  emulate -L zsh
  if (( _earwig_follow )) && _earwig_read_state; then
    if (( _earwig_active )) && [[ "http://$_earwig_s_addr|$_earwig_s_ca|$_earwig_s_bundle" != "${_EARWIG_A_URL-}|${_EARWIG_A_CA-}|${_EARWIG_A_BUNDLE-}" ]]; then
      _earwig_restore
    fi
    (( _earwig_active )) || _earwig_apply
  elif (( _earwig_active )); then
    _earwig_restore
  fi
  return $_earwig_rc
}

earwig-proxy() {
  emulate -L zsh
  case ${1-status} in
    on)
      _earwig_follow=1
      _earwig_precmd
      if (( _earwig_active )); then
        print -r -- "earwig-proxy: on. Commands started from this shell go through the earwig proxy at $_EARWIG_A_URL (their HTTPS is decrypted); ones already running are not affected."
      else
        print -r -- "earwig-proxy: on. No earwig proxy is running: this shell uses it from the first prompt after one starts (\`earwig proxy on\`, or \"HTTPS proxy for my shells\" in the earwig window)."
      fi
      ;;
    off)
      _earwig_follow=0
      (( _earwig_active )) && _earwig_restore
      print -r -- "earwig-proxy: off. The proxy and CA variables are back as they were."
      ;;
    status)
      if (( _earwig_follow )); then
        print -r -- "this shell: on (follows the shared earwig proxy)"
      else
        print -r -- "this shell: off (\`earwig-proxy on\` to follow the shared earwig proxy)"
      fi
      _earwig_read_state
      case $? in
        0) print -r -- "proxy: running on $_earwig_s_addr (pid $_earwig_s_pid)" ;;
        1) print -r -- "proxy: not running" ;;
        2) print -r -- "proxy: not running (the state file is not valid; ignored)" ;;
        *) print -r -- "proxy: not running (stale state file; ignored)" ;;
      esac
      if (( _earwig_active )); then
        print -r -- "variables: set by earwig (HTTPS_PROXY=$HTTPS_PROXY, EARWIG_PROXY_ACTIVE=1)"
      else
        print -r -- "variables: not set by earwig"
      fi
      ;;
    *)
      print -ru2 -- "usage: earwig-proxy on|off|status"
      return 2
      ;;
  esac
}

if (( ! ${+_earwig_follow} )); then
  typeset -gi _earwig_follow=@DEFAULT_ON@ _earwig_active=0
  # Started from a shell that follows the proxy: its variables came along,
  # so follow too and remove them when the proxy stops.
  if [[ ${EARWIG_PROXY_ACTIVE-} == 1 && -n ${_EARWIG_A_URL-} ]]; then
    _earwig_follow=1
    _earwig_active=1
    typeset -g _EARWIG_SAVED="${_EARWIG_SAVEDX- }"
  fi
fi
autoload -Uz add-zsh-hook
add-zsh-hook precmd _earwig_precmd
add-zsh-hook preexec _earwig_precmd
"#;

const BASH: &str = r#"# earwig shell integration for bash (earwig @VERSION@, `earwig shell-init bash`).
# Installed by `earwig install --shell-only` (a marked block in @RC@), or by
# hand: @SETUP@
# While earwig's shared proxy runs ("HTTPS proxy for my shells" in the earwig
# window, or `earwig proxy on`), a shell that follows it sends the commands it
# starts through it (decrypting their HTTPS); when it stops, the variables go
# back at the next prompt. Per shell: `earwig-proxy on|off|status`.
# Checked at each prompt (PROMPT_COMMAND). Following is @DEFAULT_NOTE@.
# The state file is read as data and validated; nothing in it is evaluated.

_earwig_state_default=@STATE_DIR@
_earwig_names=(@NAMES@)

# earwig's value for variable $1, given proxy URL $2, CA $3, bundle $4.
_earwig_value() {
  case $1 in
@VALUE_CASES@    *) REPLY= ;;
  esac
}

_earwig_path_ok() {
  case $1 in /*) ;; *) return 1 ;; esac
  local rest="${1//[[:alnum:] ._\/+@,:%=-]/}"
  [ -z "$rest" ]
}

_earwig_addr_ok() {
  local a=$1 host port
  local re4='^127\.([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})$' digits='^[0-9]{1,5}$'
  case $a in
    '[::1]:'*) port=${a#'[::1]:'} ;;
    127.*)
      host=${a%:*}
      port=${a##*:}
      [[ $host =~ $re4 ]] || return 1
      (( 10#${BASH_REMATCH[1]} <= 255 && 10#${BASH_REMATCH[2]} <= 255 && 10#${BASH_REMATCH[3]} <= 255 )) || return 1
      ;;
    *) return 1 ;;
  esac
  [[ $port =~ $digits ]] || return 1
  (( 10#$port >= 1 && 10#$port <= 65535 ))
}

# Does something accept connections on $1 (IP:port)? (One subshell, only
# when a new proxy appears.)
_earwig_port_open() {
  local host=${1%:*} port=${1##*:}
  host=${host#\[}
  host=${host%\]}
  (exec 3<>"/dev/tcp/$host/$port") 2>/dev/null
}

# Read and check the state file. 0: a live proxy, in _earwig_s_*;
# 1: no file; 2: not valid (ignored); 3: stale (ignored).
_earwig_read_state() {
  local f="${EARWIG_STATE_DIR:-$_earwig_state_default}/@STATE_FILE@"
  [[ -e $f || -L $f ]] || return 1
  [[ -f $f && ! -L $f && -O $f && -r $f ]] || return 2
  local line k v schema= addr= pid= ca= bundle= started= n=0
  local num='^[0-9]{1,20}$' pidre='^[0-9]{1,7}$'
  while IFS= read -r line || [[ -n $line ]]; do
    n=$((n + 1))
    [ "$n" -gt 64 ] && return 2
    [[ -z $line || $line == '#'* ]] && continue
    [[ $line == *=* ]] || return 2
    k=${line%%=*}
    v=${line#*=}
    case $k in
      schema) schema=$v ;;
      address) addr=$v ;;
      pid) pid=$v ;;
      ca_cert) ca=$v ;;
      ca_bundle) bundle=$v ;;
      started_ms) started=$v ;;
    esac
  done < "$f"
  [ "$schema" = 1 ] || return 2
  _earwig_addr_ok "$addr" || return 2
  [[ $pid =~ $pidre && $started =~ $num ]] || return 2
  (( 10#$pid > 1 )) || return 2
  _earwig_path_ok "$ca" && _earwig_path_ok "$bundle" || return 2
  kill -0 "$pid" 2>/dev/null || return 3
  [[ -f $ca && -f $bundle ]] || return 3
  if [ "$addr $pid $started" != "${_earwig_checked-}" ]; then
    _earwig_port_open "$addr" || return 3
    _earwig_checked="$addr $pid $started"
  fi
  _earwig_s_addr=$addr
  _earwig_s_pid=$pid
  _earwig_s_ca=$ca
  _earwig_s_bundle=$bundle
  return 0
}

# Save the variables (first time only) and export earwig's.
_earwig_apply() {
  local n o d f REPLY url="http://$_earwig_s_addr"
  if [ "${_earwig_active:-0}" != 1 ]; then
    _EARWIG_SAVED=' '
    _EARWIG_SAVEDX=' '
    export _EARWIG_SAVEDX
    for n in "${_earwig_names[@]}"; do
      [ -n "${!n+x}" ] || continue
      d=$(declare -p "$n" 2>/dev/null)
      f=${d#declare -}
      f=${f%% *}
      case $f in *a* | *A* | *i*) continue ;; esac
      _EARWIG_SAVED="$_EARWIG_SAVED$n "
      o=_EARWIG_O_$n
      case $f in
        *x*)
          _EARWIG_SAVEDX="$_EARWIG_SAVEDX$n "
          export "$o=${!n}"
          ;;
        *) printf -v "$o" '%s' "${!n}" ;;
      esac
    done
    _earwig_active=1
  fi
  for n in "${_earwig_names[@]}"; do
    _earwig_value "$n" "$url" "$_earwig_s_ca" "$_earwig_s_bundle"
    export "$n=$REPLY"
  done
  export _EARWIG_A_URL="$url" _EARWIG_A_CA="$_earwig_s_ca" _EARWIG_A_BUNDLE="$_earwig_s_bundle"
  export EARWIG_PROXY_ACTIVE=1
}

# Put back what earwig replaced; leave alone what the user changed since.
_earwig_restore() {
  local n o REPLY
  for n in "${_earwig_names[@]}"; do
    o=_EARWIG_O_$n
    _earwig_value "$n" "${_EARWIG_A_URL-}" "${_EARWIG_A_CA-}" "${_EARWIG_A_BUNDLE-}"
    if [ -n "${!n+x}" ] && [ "${!n}" = "$REPLY" ]; then
      case "${_EARWIG_SAVED-}" in
        *" $n "*)
          case "${_EARWIG_SAVEDX-}" in
            *" $n "*) export "$n=${!o}" ;;
            *)
              export -n "$n"
              printf -v "$n" '%s' "${!o}"
              ;;
          esac
          ;;
        *) unset "$n" ;;
      esac
    fi
    unset "$o"
  done
  unset _EARWIG_SAVED _EARWIG_SAVEDX _EARWIG_A_URL _EARWIG_A_CA _EARWIG_A_BUNDLE EARWIG_PROXY_ACTIVE
  _earwig_active=0
}

_earwig_precmd() {
  local _earwig_rc=$?
  if [ "${_earwig_follow:-0}" = 1 ] && _earwig_read_state; then
    if [ "${_earwig_active:-0}" = 1 ] && [ "http://$_earwig_s_addr|$_earwig_s_ca|$_earwig_s_bundle" != "${_EARWIG_A_URL-}|${_EARWIG_A_CA-}|${_EARWIG_A_BUNDLE-}" ]; then
      _earwig_restore
    fi
    [ "${_earwig_active:-0}" = 1 ] || _earwig_apply
  elif [ "${_earwig_active:-0}" = 1 ]; then
    _earwig_restore
  fi
  return $_earwig_rc
}

earwig-proxy() {
  case ${1-status} in
    on)
      _earwig_follow=1
      _earwig_precmd
      if [ "${_earwig_active:-0}" = 1 ]; then
        printf '%s\n' "earwig-proxy: on. Commands started from this shell go through the earwig proxy at $_EARWIG_A_URL (their HTTPS is decrypted); ones already running are not affected."
      else
        printf '%s\n' "earwig-proxy: on. No earwig proxy is running: this shell uses it from the first prompt after one starts (\`earwig proxy on\`, or \"HTTPS proxy for my shells\" in the earwig window)."
      fi
      ;;
    off)
      _earwig_follow=0
      [ "${_earwig_active:-0}" = 1 ] && _earwig_restore
      printf '%s\n' "earwig-proxy: off. The proxy and CA variables are back as they were."
      ;;
    status)
      if [ "${_earwig_follow:-0}" = 1 ]; then
        printf '%s\n' "this shell: on (follows the shared earwig proxy)"
      else
        printf '%s\n' "this shell: off (\`earwig-proxy on\` to follow the shared earwig proxy)"
      fi
      _earwig_read_state
      case $? in
        0) printf '%s\n' "proxy: running on $_earwig_s_addr (pid $_earwig_s_pid)" ;;
        1) printf '%s\n' "proxy: not running" ;;
        2) printf '%s\n' "proxy: not running (the state file is not valid; ignored)" ;;
        *) printf '%s\n' "proxy: not running (stale state file; ignored)" ;;
      esac
      if [ "${_earwig_active:-0}" = 1 ]; then
        printf '%s\n' "variables: set by earwig (HTTPS_PROXY=$HTTPS_PROXY, EARWIG_PROXY_ACTIVE=1)"
      else
        printf '%s\n' "variables: not set by earwig"
      fi
      ;;
    *)
      printf '%s\n' "usage: earwig-proxy on|off|status" >&2
      return 2
      ;;
  esac
}

if [ -z "${_earwig_follow+x}" ]; then
  _earwig_follow=@DEFAULT_ON@
  _earwig_active=0
  # Started from a shell that follows the proxy: its variables came along,
  # so follow too and remove them when the proxy stops.
  if [ "${EARWIG_PROXY_ACTIVE-}" = 1 ] && [ -n "${_EARWIG_A_URL-}" ]; then
    _earwig_follow=1
    _earwig_active=1
    _EARWIG_SAVED="${_EARWIG_SAVEDX- }"
  fi
fi
case ";${PROMPT_COMMAND-};" in
  *";_earwig_precmd;"*) ;;
  *) PROMPT_COMMAND="_earwig_precmd${PROMPT_COMMAND:+;$PROMPT_COMMAND}" ;;
esac
"#;
