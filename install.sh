#!/usr/bin/env bash
set -Eeuo pipefail

GITHUB_LATEST_API="https://api.github.com/repos/mriza/asus-fan-setting/releases/latest"
GITHUB_DOWNLOAD_BASE="https://github.com/mriza/asus-fan-setting/releases/download"

WORK_DIR=""

cleanup_workdir() {
    if [[ -n "${WORK_DIR:-}" && -d "${WORK_DIR}" ]]; then
        rm -rf "${WORK_DIR}"
    fi
}
trap cleanup_workdir EXIT

log_info() {
    if [[ "${FROM_UPDATER:-0}" -eq 0 ]]; then
        printf '%s\n' "$*"
    fi
}

die() {
    printf 'Error: %s\n' "$*" >&2
    exit 1
}

check_architecture() {
    local arch
    arch="$(uname -m)"
    if [[ "$arch" != "x86_64" ]]; then
        die "Unsupported architecture '$arch'. Only x86_64 is supported."
    fi
}

validate_tag() {
    local tag="$1"
    if [[ "$tag" != v* ]]; then
        tag="v${tag}"
    fi
    if [[ ! "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$ ]]; then
        die "Invalid release tag '$tag'."
    fi
    printf '%s\n' "$tag"
}

verify_payload_dir() {
    local dir="$1"
    local required=(
        "asusfanctl"
        "asusfangui"
        "systemd/asus-fan-boot.service"
        "systemd/asus-fan-wake.service"
        "systemd/asus-fan-watch.service"
        "desktop/asusfangui.desktop.in"
        "assets/asus-icon.png"
    )
    local rel
    for rel in "${required[@]}"; do
        if [[ ! -f "${dir}/${rel}" ]]; then
            return 1
        fi
    done
    return 0
}

find_local_payload() {
    local script_path="${BASH_SOURCE[0]:-}"
    if [[ -z "$script_path" || ! -f "$script_path" ]]; then
        return 1
    fi
    local script_dir
    script_dir="$(cd "$(dirname "$script_path")" && pwd)"

    if verify_payload_dir "$script_dir"; then
        RESOLVED_PAYLOAD_DIR="$script_dir"
        return 0
    fi

    if [[ -f "${script_dir}/target/release/asusfanctl" \
       && -f "${script_dir}/target/release/asusfangui" \
       && -f "${script_dir}/systemd/asus-fan-boot.service" \
       && -f "${script_dir}/systemd/asus-fan-wake.service" \
       && -f "${script_dir}/systemd/asus-fan-watch.service" \
       && -f "${script_dir}/desktop/asusfangui.desktop.in" \
       && -f "${script_dir}/assets/asus-icon.png" ]]; then
        local stage="${WORK_DIR}/local_stage"
        mkdir -p "${stage}/systemd" "${stage}/desktop" "${stage}/assets"
        cp "${script_dir}/target/release/asusfanctl" "${stage}/asusfanctl"
        cp "${script_dir}/target/release/asusfangui" "${stage}/asusfangui"
        cp "${script_dir}/systemd/asus-fan-"*.service "${stage}/systemd/"
        cp "${script_dir}/desktop/asusfangui.desktop.in" "${stage}/desktop/asusfangui.desktop.in"
        cp "${script_dir}/assets/asus-icon.png" "${stage}/assets/asus-icon.png"
        if [[ -f "${script_dir}/uninstall.sh" ]]; then
            cp "${script_dir}/uninstall.sh" "${stage}/uninstall.sh"
        fi
        RESOLVED_PAYLOAD_DIR="$stage"
        return 0
    fi

    return 1
}

extract_sha256_for_asset() {
    local checksums_file="$1"
    local asset_name="$2"
    local line digest file_part
    while IFS= read -r line || [[ -n "$line" ]]; do
        line="${line%$'\r'}"
        [[ -z "$line" || "$line" == \#* ]] && continue
        digest="${line%%[[:space:]]*}"
        file_part="${line#"$digest"}"
        file_part="${file_part#"${file_part%%[![:space:]]*}"}"
        file_part="${file_part#\*}"
        file_part="${file_part#./}"
        if [[ "$file_part" == "$asset_name" && "$digest" =~ ^[0-9a-fA-F]{64}$ ]]; then
            printf '%s\n' "${digest,,}"
            return 0
        fi
    done < "$checksums_file"
    return 1
}

download_and_verify_release() {
    local tag=""
    if [[ -n "${ASUS_FAN_VERSION:-}" ]]; then
        tag="$(validate_tag "$ASUS_FAN_VERSION")"
    else
        local release_json raw_tag
        release_json="$(curl -fsSL --proto '=https' --proto-redir '=https' --tlsv1.2 --connect-timeout 15 --max-time 30 -H "Accept: application/vnd.github+json" "$GITHUB_LATEST_API")" \
            || die "Failed to query latest GitHub Release."
        raw_tag="$(printf '%s\n' "$release_json" | grep -o '"tag_name"[[:space:]]*:[[:space:]]*"[^"]*"' | head -n1 | cut -d'"' -f4 || true)"
        [[ -n "$raw_tag" ]] || die "Failed to parse tag_name from GitHub Release response."
        tag="$(validate_tag "$raw_tag")"
    fi

    local asset_name="asus-fan-setting-${tag}-linux-x86_64.tar.gz"
    local base_url="${GITHUB_DOWNLOAD_BASE}/${tag}"
    local checksums_file="${WORK_DIR}/SHA256SUMS.txt"
    local tarball_file="${WORK_DIR}/${asset_name}"

    log_info "==> Downloading ${asset_name} and SHA256SUMS.txt (${tag})..."
    curl -fsSL --proto '=https' --proto-redir '=https' --tlsv1.2 --connect-timeout 15 --max-time 30 -o "$checksums_file" "${base_url}/SHA256SUMS.txt" \
        || die "Failed to download SHA256SUMS.txt for ${tag}."
    curl -fsSL --proto '=https' --proto-redir '=https' --tlsv1.2 --connect-timeout 15 --max-time 180 -o "$tarball_file" "${base_url}/${asset_name}" \
        || die "Failed to download ${asset_name}."

    local expected_digest
    expected_digest="$(extract_sha256_for_asset "$checksums_file" "$asset_name")" \
        || die "Missing SHA-256 checksum entry for ${asset_name} in SHA256SUMS.txt."

    printf '%s  %s\n' "$expected_digest" "$tarball_file" > "${WORK_DIR}/expected.sha256"
    sha256sum -c "${WORK_DIR}/expected.sha256" >/dev/null \
        || die "SHA-256 checksum verification failed for ${asset_name}."

    local extract_dir="${WORK_DIR}/extract"
    mkdir -p "$extract_dir"
    tar -xzf "$tarball_file" -C "$extract_dir"

    if verify_payload_dir "$extract_dir"; then
        RESOLVED_PAYLOAD_DIR="$extract_dir"
        return 0
    fi

    local nested="${extract_dir}/asus-fan-setting-${tag}-linux-x86_64"
    if verify_payload_dir "$nested"; then
        RESOLVED_PAYLOAD_DIR="$nested"
        return 0
    fi

    local candidate
    for candidate in "${extract_dir}"/*; do
        if [[ -d "$candidate" ]] && verify_payload_dir "$candidate"; then
            RESOLVED_PAYLOAD_DIR="$candidate"
            return 0
        fi
    done

    die "Extracted archive does not contain required release files."
}

resolve_target_user_home() {
    local target_user="$1"
    local root_prefix="$2"
    if [[ -z "$target_user" || "$target_user" == "root" ]]; then
        printf 'Error: Unable to detect a non-root desktop user. Run as a regular user (without su -).\n' >&2
        return 1
    fi
    local passwd_entry target_home
    passwd_entry="$(getent passwd "$target_user" || true)"
    target_home="$(printf '%s\n' "$passwd_entry" | cut -d: -f6)"
    if [[ -z "$target_home" || "$target_home" != /* ]]; then
        printf 'Error: Failed to resolve home directory for user %s via getent.\n' "$target_user" >&2
        return 1
    fi
    if [[ -n "$root_prefix" ]]; then
        target_home="${root_prefix}${target_home}"
    fi
    if [[ ! -d "$target_home" ]]; then
        printf 'Error: Resolved home directory does not exist: %s\n' "$target_home" >&2
        return 1
    fi
    printf '%s\n' "$target_home"
}

atomic_install_file() {
    local mode="$1"
    local src="$2"
    local dst="$3"
    local dir tmp
    dir="$(dirname "$dst")"
    mkdir -p "$dir"
    tmp="$(mktemp "${dir}/.tmp.XXXXXX")"
    cp "$src" "$tmp"
    chmod "$mode" "$tmp"
    mv -f "$tmp" "$dst"
}

run_as_target_user() {
    local target_user="$1"
    shift
    if [[ $EUID -ne 0 ]]; then
        "$@"
    elif command -v runuser &>/dev/null; then
        runuser -u "$target_user" -- "$@"
    elif command -v sudo &>/dev/null; then
        sudo -u "$target_user" -- "$@"
    else
        printf 'Error: Neither runuser nor sudo is available to drop privileges for %s.\n' "$target_user" >&2
        return 1
    fi
}

install_user_file_from_stdin() {
    local target_user="$1"
    local mode="$2"
    local dst="$3"
    run_as_target_user "$target_user" bash -c \
        'set -euo pipefail; mode="$1"; dst="$2"; dir="$(dirname "$dst")"; mkdir -p "$dir"; tmp="$(mktemp "${dir}/.tmp.XXXXXX")"; trap '\''rm -f "$tmp"'\'' EXIT; cat > "$tmp"; chmod "$mode" "$tmp"; mv -f "$tmp" "$dst"; trap - EXIT' \
        _ "$mode" "$dst"
}

atomic_symlink() {
    local target="$1"
    local link_path="$2"
    local dir tmp
    dir="$(dirname "$link_path")"
    mkdir -p "$dir"
    tmp="$(mktemp "${dir}/.tmp.link.XXXXXX")"
    rm -f "$tmp"
    ln -s "$target" "$tmp"
    mv -Tf "$tmp" "$link_path"
}

install_sudoers_rule() {
    local target_user="$1"
    local sudoers_dir="$2"
    local rule tmp
    mkdir -p "$sudoers_dir"
    rule="${target_user} ALL=(root) NOPASSWD: /usr/local/bin/asusfanctl status, /usr/local/bin/asusfanctl status --with-curves, /usr/local/bin/asusfanctl setup, /usr/local/bin/asusfanctl set-mode factory, /usr/local/bin/asusfanctl set-mode auto, /usr/local/bin/asusfanctl set-mode quiet, /usr/local/bin/asusfanctl set-mode balanced, /usr/local/bin/asusfanctl set-mode performance, /usr/local/bin/asusfanctl set-mode user1, /usr/local/bin/asusfanctl set-mode user2, /usr/local/bin/asusfanctl save-profile user1, /usr/local/bin/asusfanctl save-profile user2, /usr/local/bin/asusfanctl clear-logs, /usr/local/bin/asusfanctl sync, /usr/local/bin/asusfanctl reset, /usr/local/bin/asusfanctl check-update, /usr/local/bin/asusfanctl self-update"
    tmp="$(mktemp "${sudoers_dir}/.asusfanctl.tmp.XXXXXX")"
    printf '%s\n' "$rule" > "$tmp"
    chmod 0440 "$tmp"
    if ! visudo -cf "$tmp" >/dev/null; then
        rm -f "$tmp"
        printf 'Error: visudo validation failed for sudoers rule.\n' >&2
        return 1
    fi
    mv -f "$tmp" "${sudoers_dir}/asusfanctl"
}

WATCH_STOPPED=0

on_install_err() {
    local rc=$?
    trap - ERR
    if [[ "${WATCH_STOPPED:-0}" -eq 1 ]]; then
        printf 'Installation failed mid-replace; attempting to restart asus-fan-watch.service...\n' >&2
        systemctl daemon-reload &>/dev/null || true
        systemctl start asus-fan-watch.service &>/dev/null || true
    fi
    exit "$rc"
}

run_privileged_install() {
    local payload_dir="$1"
    local from_updater="${2:-0}"
    local root_prefix="${3:-}"

    if [[ $EUID -eq 0 ]]; then
        root_prefix=""
    fi

    local target_user="${TARGET_USER:-${SUDO_USER:-}}"
    local target_home
    target_home="$(resolve_target_user_home "$target_user" "$root_prefix")"

    local opt_dir="${root_prefix}/opt/asus-fan-ctl"
    local state_dir="${root_prefix}/var/lib/asus-fan-ctl"
    local systemd_etc_dir="${root_prefix}/etc/systemd/system"
    local sudoers_dir="${root_prefix}/etc/sudoers.d"
    local usr_local_bin="${root_prefix}/usr/local/bin"

    local is_update=0
    local is_v1_upgrade=0
    if [[ -d "$opt_dir" \
       || -e "${usr_local_bin}/asusfanctl" \
       || -e "${usr_local_bin}/asus-fan-ctl" \
       || -e "${systemd_etc_dir}/asus-fan-boot.service" \
       || -e "${systemd_etc_dir}/asus-fan-service.service" ]]; then
        is_update=1
    fi
    if [[ -f "${state_dir}/factory_backup.env" \
       || -f "${state_dir}/default.env" \
       || -f "${state_dir}/aggressive.env" \
       || -f "${state_dir}/mode" \
       || -f "${opt_dir}/rog-fan-switcher.py" \
       || -e "${systemd_etc_dir}/asus-fan-service.service" ]]; then
        is_v1_upgrade=1
    fi

    WATCH_STOPPED=0
    trap 'on_install_err' ERR

    if [[ $is_update -eq 1 || $from_updater -eq 1 ]] || systemctl is-active --quiet asus-fan-watch.service 2>/dev/null; then
        systemctl stop asus-fan-watch.service &>/dev/null || true
        WATCH_STOPPED=1
        systemctl stop asus-fan-watcher.service &>/dev/null || true
    fi

    # 1. Validate and atomically install explicit sudoers allowlist BEFORE replacing binaries
    install_sudoers_rule "$target_user" "$sudoers_dir"

    # 2. Atomically install root-owned CLI/daemon and systemd unit definitions
    atomic_install_file 0755 "${payload_dir}/asusfanctl" "${opt_dir}/bin/asusfanctl"
    atomic_install_file 0644 "${payload_dir}/systemd/asus-fan-boot.service" "${opt_dir}/systemd/asus-fan-boot.service"
    atomic_install_file 0644 "${payload_dir}/systemd/asus-fan-wake.service" "${opt_dir}/systemd/asus-fan-wake.service"
    atomic_install_file 0644 "${payload_dir}/systemd/asus-fan-watch.service" "${opt_dir}/systemd/asus-fan-watch.service"
    if [[ -f "${payload_dir}/uninstall.sh" ]]; then
        atomic_install_file 0755 "${payload_dir}/uninstall.sh" "${opt_dir}/uninstall.sh"
    fi

    local ctl_target="/opt/asus-fan-ctl/bin/asusfanctl"
    local unit_prefix="/opt/asus-fan-ctl/systemd"
    if [[ -n "$root_prefix" ]]; then
        ctl_target="${opt_dir}/bin/asusfanctl"
        unit_prefix="${opt_dir}/systemd"
    fi
    atomic_symlink "$ctl_target" "${usr_local_bin}/asusfanctl"

    # 3. Atomically install user-space GPUI app, icon, and rendered .desktop entry
    local gui_bin="${target_home}/.local/bin/asusfangui"
    local gui_icon="${target_home}/.local/share/icons/hicolor/128x128/apps/asusfangui.png"
    local gui_desktop="${target_home}/.local/share/applications/asusfangui.desktop"
    local desktop_tpl desktop_rendered
    desktop_tpl="$(<"${payload_dir}/desktop/asusfangui.desktop.in")"
    desktop_rendered="${desktop_tpl//__EXEC__/$gui_bin}"
    desktop_rendered="${desktop_rendered//__ICON__/$gui_icon}"

    install_user_file_from_stdin "$target_user" 0755 "$gui_bin" < "${payload_dir}/asusfangui"
    install_user_file_from_stdin "$target_user" 0644 "$gui_icon" < "${payload_dir}/assets/asus-icon.png"
    printf '%s\n' "$desktop_rendered" | install_user_file_from_stdin "$target_user" 0644 "$gui_desktop"

    if command -v desktop-file-validate &>/dev/null; then
        run_as_target_user "$target_user" desktop-file-validate "$gui_desktop" &>/dev/null || true
    fi
    if command -v update-desktop-database &>/dev/null; then
        run_as_target_user "$target_user" update-desktop-database "${target_home}/.local/share/applications" &>/dev/null || true
    fi
    run_as_target_user "$target_user" touch -c "${target_home}/.local/share/icons/hicolor" &>/dev/null || true
    if command -v gtk-update-icon-cache &>/dev/null; then
        run_as_target_user "$target_user" gtk-update-icon-cache -f -t "${target_home}/.local/share/icons/hicolor" &>/dev/null || true
    fi
    if [[ -z "$root_prefix" ]]; then
        if command -v kbuildsycoca6 &>/dev/null; then
            run_as_target_user "$target_user" kbuildsycoca6 --noincremental &>/dev/null || true
        elif command -v kbuildsycoca5 &>/dev/null; then
            run_as_target_user "$target_user" kbuildsycoca5 --noincremental &>/dev/null || true
        fi
    fi

    # 4. State preservation & legacy Python v1/v2 cleanup
    local need_setup_notice=0
    if [[ $is_v1_upgrade -eq 1 ]]; then
        mkdir -p "${state_dir}/legacy-v1-backup"
        local legacy_state
        for legacy_state in factory_backup.env default.env aggressive.env mode; do
            if [[ -e "${state_dir}/${legacy_state}" ]]; then
                mv -f "${state_dir}/${legacy_state}" "${state_dir}/legacy-v1-backup/${legacy_state}"
            fi
        done
        need_setup_notice=1
    fi

    rm -rf "${opt_dir}/asus_fan" \
           "${opt_dir}/assets" \
           "${opt_dir}/desktop"
    rm -f "${opt_dir}/bin/asus-fan-ctl" \
          "${opt_dir}/bin/asus-fan-switcher" \
          "${opt_dir}/bin/rog-fan-switcher" \
          "${opt_dir}/asus-fan-ctl" \
          "${opt_dir}/asus-fan-service" \
          "${opt_dir}/rog-fan-switcher.py" \
          "${opt_dir}/asus-fan-service.service" \
          "${opt_dir}/asus-fan-wake.service" \
          "${usr_local_bin}/asus-fan-ctl" \
          "${usr_local_bin}/asus-fan-switcher" \
          "${usr_local_bin}/rog-fan-switcher" \
          "${usr_local_bin}/asus-fan-service" \
          "${usr_local_bin}/asus-fan-watcher" \
          "${sudoers_dir}/asus-fan-ctl" \
          "${root_prefix}/usr/share/applications/asus-fan-switcher.desktop" \
          "${root_prefix}/usr/share/applications/rog-fan-switcher.desktop" \
          "${root_prefix}/usr/local/share/applications/asus-fan-switcher.desktop" \
          "${root_prefix}/usr/local/share/applications/rog-fan-switcher.desktop"

    # 5. Disable legacy systemd units & activate current units
    local old_unit
    for old_unit in asus-fan-service.service asus-fan-watcher.service asus-fan-ctl.service; do
        systemctl disable --now "$old_unit" &>/dev/null || true
        rm -f "${systemd_etc_dir}/${old_unit}"
    done

    atomic_symlink "${unit_prefix}/asus-fan-boot.service" "${systemd_etc_dir}/asus-fan-boot.service"
    atomic_symlink "${unit_prefix}/asus-fan-wake.service" "${systemd_etc_dir}/asus-fan-wake.service"
    atomic_symlink "${unit_prefix}/asus-fan-watch.service" "${systemd_etc_dir}/asus-fan-watch.service"

    systemctl daemon-reload
    systemctl enable asus-fan-boot.service
    systemctl enable asus-fan-wake.service &>/dev/null || true
    systemctl enable asus-fan-watch.service
    systemctl restart asus-fan-boot.service &>/dev/null || true
    systemctl start asus-fan-watch.service

    WATCH_STOPPED=0
    trap - ERR

    if [[ $from_updater -eq 0 ]]; then
        if [[ $is_update -eq 1 ]]; then
            printf 'Update complete!\n'
        else
            printf 'Installation complete!\n'
        fi
        printf -- '- CLI/daemon installed at: %s/bin/asusfanctl (/usr/local/bin/asusfanctl)\n' "$opt_dir"
        printf -- '- Desktop GUI installed at: %s\n' "$gui_bin"
        printf -- '- Desktop entry: %s\n' "$gui_desktop"
        if [[ $need_setup_notice -eq 1 ]]; then
            printf -- '- Upgrade note (v1 -> v2+): Run Setup once via the GUI or sudo asusfanctl setup.\n'
        fi
    fi
}

main() {
    FROM_UPDATER=0
    local payload_arg=""

    while [[ $# -gt 0 ]]; do
        case "$1" in
            --from-updater)
                FROM_UPDATER=1
                shift
                ;;
            --payload-dir)
                [[ $# -ge 2 ]] || die "--payload-dir requires a directory path."
                payload_arg="$2"
                shift 2
                ;;
            *)
                printf 'Unknown option: %s\n' "$1" >&2
                exit 2
                ;;
        esac
    done

    check_architecture

    local root_prefix=""
    if [[ $EUID -ne 0 && -n "${ASUS_FAN_TEST_ROOT:-}" ]]; then
        root_prefix="${ASUS_FAN_TEST_ROOT%/}"
    fi

    WORK_DIR="$(mktemp -d)"

    RESOLVED_PAYLOAD_DIR=""
    if [[ $FROM_UPDATER -eq 1 ]]; then
        download_and_verify_release
    elif [[ -n "$payload_arg" ]]; then
        verify_payload_dir "$payload_arg" || die "Missing required files in payload directory: $payload_arg"
        RESOLVED_PAYLOAD_DIR="$payload_arg"
    elif find_local_payload; then
        :
    else
        download_and_verify_release
    fi
    local payload_dir="$RESOLVED_PAYLOAD_DIR"

    if [[ $EUID -ne 0 && -z "$root_prefix" ]]; then
        local current_user="${USER:-$(id -un)}"
        if [[ -z "$current_user" || "$current_user" == "root" ]]; then
            die "Unable to detect a non-root desktop user."
        fi
        local priv_script="${WORK_DIR}/privileged-install.sh"
        {
            printf '#!/usr/bin/env bash\n'
            printf 'set -Eeuo pipefail\n'
            declare -f resolve_target_user_home
            declare -f atomic_install_file
            declare -f run_as_target_user
            declare -f install_user_file_from_stdin
            declare -f atomic_symlink
            declare -f install_sudoers_rule
            declare -f on_install_err
            declare -f run_privileged_install
            printf 'run_privileged_install %q %q %q\n' "$payload_dir" "$FROM_UPDATER" ""
        } > "$priv_script"
        chmod 0700 "$priv_script"
        sudo TARGET_USER="$current_user" bash "$priv_script"
    else
        run_privileged_install "$payload_dir" "$FROM_UPDATER" "$root_prefix"
    fi
}

main "$@"
