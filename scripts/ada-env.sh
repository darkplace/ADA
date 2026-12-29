# shellcheck shell=sh
# POSIX utilities shared by nsh.sh and ADA's packaging, install and verification
# scripts. They assume no bash, Python, GNU utilities, hardware, vendor or
# architecture: they detect the real OS and architecture and fail with a literal
# message naming the detected value or the missing prerequisite.

# Detects the real OS and architecture in ADA_HOST_OS / ADA_HOST_ARCH.
# On an unsupported value it leaves ADA_HOST_OS=unknown or ADA_HOST_ARCH=unknown
# and keeps the raw value in ADA_HOST_OS_RAW / ADA_HOST_ARCH_RAW.
ada_detect_os_arch() {
  ADA_HOST_OS=unknown
  ADA_HOST_OS_RAW=
  ADA_HOST_ARCH=unknown
  ADA_HOST_ARCH_RAW=

  if command -v uname >/dev/null 2>&1; then
    ADA_HOST_OS_RAW=$(uname -s 2>/dev/null) || ADA_HOST_OS_RAW=
  fi
  case $ADA_HOST_OS_RAW in
    Linux) ADA_HOST_OS=linux ;;
    Darwin) ADA_HOST_OS=macos ;;
    MINGW*|MSYS*|CYGWIN*|Windows_NT) ADA_HOST_OS=windows ;;
    *)
      if [ "${OS:-}" = Windows_NT ]; then
        ADA_HOST_OS=windows
      fi
      ;;
  esac

  if command -v uname >/dev/null 2>&1; then
    ADA_HOST_ARCH_RAW=$(uname -m 2>/dev/null) || ADA_HOST_ARCH_RAW=
  fi

  # On macOS, an x86_64 process under Rosetta on arm64 hardware reports x86_64
  # via uname; sysctl.proc_translated=1 reveals the translation and the real
  # machine architecture is arm64.
  if [ "$ADA_HOST_OS" = macos ] && command -v sysctl >/dev/null 2>&1; then
    _ada_translated=$(sysctl -n sysctl.proc_translated 2>/dev/null) || _ada_translated=
    if [ "$_ada_translated" = 1 ]; then
      ADA_HOST_ARCH_RAW=arm64
    fi
  fi

  # On Windows, a 32-bit shell can report i386/i686 even when the machine is
  # 64-bit; the real process value wins (PROCESSOR_ARCHITEW6432 takes priority
  # over PROCESSOR_ARCHITECTURE).
  if [ "$ADA_HOST_OS" = windows ]; then
    case $ADA_HOST_ARCH_RAW in
      x86|i386|i486|i586|i686)
        if [ -n "${PROCESSOR_ARCHITEW6432:-}" ]; then
          ADA_HOST_ARCH_RAW=$PROCESSOR_ARCHITEW6432
        elif [ -n "${PROCESSOR_ARCHITECTURE:-}" ]; then
          ADA_HOST_ARCH_RAW=$PROCESSOR_ARCHITECTURE
        fi
        ;;
    esac
    if [ -z "$ADA_HOST_ARCH_RAW" ] && [ -n "${PROCESSOR_ARCHITECTURE:-}" ]; then
      ADA_HOST_ARCH_RAW=$PROCESSOR_ARCHITECTURE
    fi
  fi

  case $ADA_HOST_ARCH_RAW in
    x86_64|X86_64|amd64|AMD64|x64|x86-64) ADA_HOST_ARCH=x86_64 ;;
    aarch64|AARCH64|arm64|ARM64) ADA_HOST_ARCH=arm64 ;;
  esac
}

# Prints a labelled error and exits 1.
ada_die() {
  _ada_label=$1
  shift
  printf '%s: %s\n' "$_ada_label" "$*" >&2
  exit 1
}

# Checks that a command exists in PATH.
ada_need_tool() {
  _ada_label=$1
  _ada_cmd=$2
  _ada_desc=$3
  if ! command -v "$_ada_cmd" >/dev/null 2>&1; then
    printf '%s: missing prerequisite %s (%s)\n' "$_ada_label" "$_ada_cmd" "$_ada_desc" >&2
    exit 1
  fi
}

# Returns 0 if any SHA-256 checker is available.
ada_have_sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    return 0
  fi
  if command -v shasum >/dev/null 2>&1; then
    return 0
  fi
  if command -v openssl >/dev/null 2>&1; then
    return 0
  fi
  for _ada_cmd in powershell.exe powershell pwsh; do
    if command -v "$_ada_cmd" >/dev/null 2>&1; then
      return 0
    fi
  done
  return 1
}

# Computes the SHA-256 (lowercase) of a file with portable alternatives:
# sha256sum -> shasum -a 256 -> openssl dgst -sha256 -> PowerShell Get-FileHash.
# Returns 1 if none is available.
ada_sha256_file() {
  _ada_file=$1
  _ada_hash=
  if command -v sha256sum >/dev/null 2>&1; then
    _ada_hash=$(sha256sum "$_ada_file" 2>/dev/null) || return 1
    _ada_hash=${_ada_hash%% *}
  elif command -v shasum >/dev/null 2>&1; then
    _ada_hash=$(shasum -a 256 "$_ada_file" 2>/dev/null) || return 1
    _ada_hash=${_ada_hash%% *}
  elif command -v openssl >/dev/null 2>&1; then
    _ada_out=$(openssl dgst -sha256 "$_ada_file" 2>/dev/null) || return 1
    _ada_hash=${_ada_out##* }
  else
    for _ada_cmd in powershell.exe powershell pwsh; do
      if command -v "$_ada_cmd" >/dev/null 2>&1; then
        _ada_path=$_ada_file
        if [ "${ADA_HOST_OS:-}" = windows ] && command -v cygpath >/dev/null 2>&1; then
          _ada_path=$(cygpath -w "$_ada_file")
        fi
        _ada_out=$(PWSH_HASH_PATH=$_ada_path "$_ada_cmd" -NoProfile -NonInteractive \
          -Command '(Get-FileHash -Algorithm SHA256 -LiteralPath $env:PWSH_HASH_PATH).Hash' 2>/dev/null) || return 1
        _ada_hash=$(printf '%s' "$_ada_out" | tr -d '\r\n ')
        break
      fi
    done
    [ -n "$_ada_hash" ] || return 1
  fi
  if [ "${#_ada_hash}" -ne 64 ]; then
    return 1
  fi
  printf '%s\n' "$_ada_hash" | tr 'A-F' 'a-f'
}

# Finds Python 3 (PYTHON, python3 or python) and leaves the command in ADA_PYTHON.
ada_find_python() {
  _ada_label=$1
  ADA_PYTHON=
  if [ -n "${PYTHON:-}" ]; then
    if command -v "$PYTHON" >/dev/null 2>&1 &&
      "$PYTHON" -c 'import sys; raise SystemExit(0 if sys.version_info[0] == 3 else 1)' >/dev/null 2>&1; then
      ADA_PYTHON=$PYTHON
      return 0
    fi
    printf '%s: PYTHON=%s is not an executable Python 3\n' "$_ada_label" "$PYTHON" >&2
    exit 1
  fi
  for _ada_cmd in python3 python; do
    if command -v "$_ada_cmd" >/dev/null 2>&1 &&
      "$_ada_cmd" -c 'import sys; raise SystemExit(0 if sys.version_info[0] == 3 else 1)' >/dev/null 2>&1; then
      ADA_PYTHON=$_ada_cmd
      return 0
    fi
  done
  printf '%s: Python 3 is required (tried: python3, python; none is an executable Python 3)\n' "$_ada_label" >&2
  exit 1
}

# Strictly validates the whole pin file: comment or blank lines ignored; each
# entry is exactly three fields <os>/<arch> <sha256> <binary>, with a supported
# key, 64 hex chars and a binary matching the OS (nsh on Unix, nsh.exe on
# Windows), with no duplicate keys.
ada_pin_validate() {
  _pv_label=$1
  _pv_file=$2
  _pv_host="${ADA_HOST_OS:-unknown}/${ADA_HOST_ARCH:-unknown}"
  if [ ! -r "$_pv_file" ]; then
    ada_die "$_pv_label" "missing pin $_pv_file (detected OS/architecture: $_pv_host)"
  fi
  _pv_seen=' '
  _pv_n=0
  _pv_cr=$(printf '\r')
  while IFS= read -r _pv_line || [ -n "$_pv_line" ]; do
    _pv_n=$((_pv_n + 1))
    _pv_t=${_pv_line%"$_pv_cr"}
    while :; do
      case $_pv_t in
        ' '*) _pv_t=${_pv_t# } ;;
        '	'*) _pv_t=${_pv_t#	} ;;
        *) break ;;
      esac
    done
    case $_pv_t in
      ''|'#'*) continue ;;
    esac
    set -f
    # shellcheck disable=SC2086
    set -- $_pv_t
    set +f
    if [ $# -ne 3 ]; then
      ada_die "$_pv_label" "malformed pin in $_pv_file line $_pv_n: expected 3 fields <os>/<arch> <sha256> <binary> (detected OS/architecture: $_pv_host)"
    fi
    _pv_key=$1
    _pv_hash=$2
    _pv_bin=$3
    case $_pv_key in
      linux/x86_64|linux/arm64|macos/x86_64|macos/arm64|windows/x86_64|windows/arm64) ;;
      *)
        ada_die "$_pv_label" "malformed pin in $_pv_file line $_pv_n: unsupported key '$_pv_key' (detected OS/architecture: $_pv_host)"
        ;;
    esac
    case $_pv_key in
      windows/*)
        if [ "$_pv_bin" != nsh.exe ]; then
          ada_die "$_pv_label" "malformed pin in $_pv_file line $_pv_n: windows requires binary nsh.exe (found: $_pv_bin; detected OS/architecture: $_pv_host)"
        fi
        ;;
      *)
        if [ "$_pv_bin" != nsh ]; then
          ada_die "$_pv_label" "malformed pin in $_pv_file line $_pv_n: $_pv_key requires binary nsh (found: $_pv_bin; detected OS/architecture: $_pv_host)"
        fi
        ;;
    esac
    case $_pv_hash in
      ''|*[!0-9a-fA-F]*)
        ada_die "$_pv_label" "malformed pin in $_pv_file line $_pv_n: hash is not 64 hexadecimal characters (detected OS/architecture: $_pv_host)"
        ;;
    esac
    if [ "${#_pv_hash}" -ne 64 ]; then
      ada_die "$_pv_label" "malformed pin in $_pv_file line $_pv_n: hash is not 64 hexadecimal characters (detected OS/architecture: $_pv_host)"
    fi
    case $_pv_seen in
      *" $_pv_key "*) ada_die "$_pv_label" "duplicate pin for $_pv_key in $_pv_file line $_pv_n (detected OS/architecture: $_pv_host)" ;;
    esac
    _pv_seen="$_pv_seen$_pv_key "
  done < "$_pv_file"
}

# Validates the pin file and leaves the hash (lowercase) of the <os>/<arch>
# entry in ADA_PIN_HASH. Missing entry or malformed pin: literal error and exit
# 1; never falls back to another OS/architecture.
ada_pin_lookup() {
  _pl_label=$1
  _pl_file=$2
  _pl_os=$3
  _pl_arch=$4
  ada_pin_validate "$_pl_label" "$_pl_file"
  _pl_key="$_pl_os/$_pl_arch"
  _pl_found=0
  _pl_hash=
  _pl_cr=$(printf '\r')
  while IFS= read -r _pl_line || [ -n "$_pl_line" ]; do
    _pl_t=${_pl_line%"$_pl_cr"}
    while :; do
      case $_pl_t in
        ' '*) _pl_t=${_pl_t# } ;;
        '	'*) _pl_t=${_pl_t#	} ;;
        *) break ;;
      esac
    done
    case $_pl_t in
      ''|'#'*) continue ;;
    esac
    set -f
    # shellcheck disable=SC2086
    set -- $_pl_t
    set +f
    if [ "$1" = "$_pl_key" ]; then
      _pl_hash=$(printf '%s' "$2" | tr 'A-F' 'a-f')
      _pl_found=1
    fi
  done < "$_pl_file"
  if [ "$_pl_found" -ne 1 ]; then
    ada_die "$_pl_label" "missing entry $_pl_key in $_pl_file (detected OS/architecture: $_pl_os/$_pl_arch)"
  fi
  ADA_PIN_HASH=$_pl_hash
}
