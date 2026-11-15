# Everything a pre-3.0 install (the app was called Hoarder, 1.0 … 2.9) can
# have left on a Mac, and the functions that take it down. Sourced by
# install.sh and uninstall.sh; expects info/ok/warn, IS_MAC, UID_NUM and
# BIN_DIR from the caller.
#
# Where each version put things:
#   1.0.x   binary in $PREFIX/bin, data in ~/Library/Application Support/Hoarder,
#           autostart as a System Events login item named "Hoarder"
#   1.1+    /Applications/Hoarder.app, ~/.hoarder (1.x copied the Application
#           Support files there), LaunchAgent Hoarder.plist (label Hoarder;
#           some 2.x builds also wrote com.dhishumb.hoarder.plist)
#   all     Secret values in the Keychain under service "Hoarder", the
#           self-signed certificate "hoarder-codesign", the Accessibility
#           grant for bundle id com.dhishumb.hoarder, and the per-bundle-id
#           caches macOS keeps under ~/Library.
#
# The data under ~/.hoarder is read by the Pluck daemon on its first start
# (src/migrate.rs), which writes ~/.hoarder/MIGRATED-TO-PLUCK; the Secret
# values move to the "Pluck" service with `pluck migrate` (or one by one as
# they are pasted). Callers must not call hoarder_remove_data /
# hoarder_purge_keychain before those have happened — see
# hoarder_migration_complete.

OLD_NAME="Hoarder"
OLD_CLI="hoarder"
OLD_BUNDLE_ID="com.dhishumb.hoarder"
OLD_KEYCHAIN_SERVICE="Hoarder"
OLD_CERT="hoarder-codesign"
OLD_DATA_DIR="$HOME/.hoarder"
OLD_APP_SUPPORT="$HOME/Library/Application Support/${OLD_NAME}"
OLD_MARKER="$OLD_DATA_DIR/MIGRATED-TO-PLUCK"
OLD_LABELS=("$OLD_NAME" "$OLD_BUNDLE_ID")

# Paths the old app or macOS created for it (not the data).
hoarder_app_paths() {
    printf '%s\n' \
        "/Applications/${OLD_NAME}.app" \
        "$HOME/Applications/${OLD_NAME}.app" \
        "$HOME/Library/Caches/${OLD_BUNDLE_ID}" \
        "$HOME/Library/WebKit/${OLD_BUNDLE_ID}" \
        "$HOME/Library/HTTPStorages/${OLD_BUNDLE_ID}" \
        "$HOME/Library/Preferences/${OLD_BUNDLE_ID}.plist" \
        "$HOME/Library/Saved Application State/${OLD_BUNDLE_ID}.savedState" \
        "$HOME/Library/Logs/${OLD_NAME}"
}

# Copies of the old CLI, wherever an installer or `cargo install` put one.
hoarder_cli_paths() {
    printf '%s\n' "$BIN_DIR/$OLD_CLI" "$HOME/.local/bin/$OLD_CLI" \
        "/usr/local/bin/$OLD_CLI" "$HOME/.cargo/bin/$OLD_CLI" | awk '!seen[$0]++'
}

# Is any trace of the old install left? (Data, keychain and cert included.)
hoarder_present() {
    local p
    while IFS= read -r p; do [[ -e "$p" || -L "$p" ]] && return 0; done < <(hoarder_app_paths; hoarder_cli_paths)
    [[ -e "$OLD_DATA_DIR" || -e "$OLD_APP_SUPPORT" ]] && return 0
    if [[ "$IS_MAC" == "1" ]]; then
        local l
        for l in "${OLD_LABELS[@]}"; do
            [[ -e "$HOME/Library/LaunchAgents/${l}.plist" ]] && return 0
        done
        pgrep -x "$OLD_CLI" >/dev/null 2>&1 && return 0
        security find-generic-password -s "$OLD_KEYCHAIN_SERVICE" >/dev/null 2>&1 && return 0
        security find-certificate -c "$OLD_CERT" >/dev/null 2>&1 && return 0
    fi
    return 1
}

# Unload every old LaunchAgent (KeepAlive would restart the app), stop the
# process, remove the plists and the 1.x login item.
hoarder_stop() {
    local l plist
    if [[ "$IS_MAC" == "1" ]]; then
        for l in "${OLD_LABELS[@]}"; do
            if launchctl bootout "gui/$UID_NUM/$l" >/dev/null 2>&1; then
                info "unloaded the $l LaunchAgent"
            fi
        done
    fi
    if pgrep -x "$OLD_CLI" >/dev/null 2>&1; then
        info "stopping the running ${OLD_NAME}…"
        pkill -TERM -x "$OLD_CLI" 2>/dev/null || true
        for _ in $(seq 1 20); do
            pgrep -x "$OLD_CLI" >/dev/null 2>&1 || break
            sleep 0.25
        done
        pkill -KILL -x "$OLD_CLI" 2>/dev/null || true
        ok "stopped $OLD_CLI"
    fi
    for l in "${OLD_LABELS[@]}"; do
        plist="$HOME/Library/LaunchAgents/${l}.plist"
        if [[ -e "$plist" || -L "$plist" ]]; then
            rm -f "$plist" && ok "removed $plist"
        fi
    done
    if [[ "$IS_MAC" == "1" ]]; then
        # 1.0.x autostarted through a login item. Asking System Events can
        # raise a one-time Automation prompt; a refusal just leaves it.
        local out
        out="$(osascript -e "tell application \"System Events\" to if exists login item \"${OLD_NAME}\" then delete login item \"${OLD_NAME}\"" 2>/dev/null || true)"
        [[ -n "$out" ]] && ok "removed the ${OLD_NAME} login item"
    fi
    return 0
}

# Every copy of the old CLI. One we cannot delete is named with the command.
hoarder_remove_cli() {
    local p
    while IFS= read -r p; do
        if [[ -e "$p" || -L "$p" ]]; then
            if rm -f "$p" 2>/dev/null; then
                ok "removed $p"
            else
                warn "could not remove $p — run: sudo rm -f \"$p\""
            fi
        fi
    done < <(hoarder_cli_paths)
}

# A 1.0.x install kept its files in Application Support and never had
# ~/.hoarder. Give the Pluck daemon's migration (which reads ~/.hoarder
# only) the same files 1.1+ would have copied there. No-op once either
# ~/.hoarder has data or ~/.pluck has items.
hoarder_seed_data_dir() {
    local f
    [[ -d "$OLD_APP_SUPPORT" ]] || return 0
    [[ -e "$OLD_DATA_DIR/history.json" || -e "$OLD_DATA_DIR/items.json" || -e "$OLD_MARKER" ]] && return 0
    [[ -e "$HOME/.pluck/items.json" ]] && return 0
    for f in config.json permanent.json history.json secrets.json; do
        if [[ -f "$OLD_APP_SUPPORT/$f" && ! -e "$OLD_DATA_DIR/$f" ]]; then
            mkdir -p "$OLD_DATA_DIR" && chmod 700 "$OLD_DATA_DIR"
            cp "$OLD_APP_SUPPORT/$f" "$OLD_DATA_DIR/$f" && info "copied 1.0-era $f into $OLD_DATA_DIR for migration"
        fi
    done
}

# True when ~/.hoarder is gone, or the Pluck daemon's migration ran and
# skipped nothing (a skipped file is the one thing the data dir is still
# needed for).
hoarder_migration_complete() {
    [[ -e "$OLD_DATA_DIR" ]] || return 0
    [[ -f "$OLD_MARKER" ]] || return 1
    ! grep -q '^skipped' "$OLD_MARKER"
}

# The app bundle and what macOS kept for its bundle id; also forgets its
# Accessibility grant.
hoarder_remove_app() {
    local p
    while IFS= read -r p; do
        if [[ -e "$p" || -L "$p" ]]; then
            rm -rf "$p" && ok "removed $p"
        fi
    done < <(hoarder_app_paths)
    if [[ "$IS_MAC" == "1" ]]; then
        tccutil reset Accessibility "$OLD_BUNDLE_ID" >/dev/null 2>&1 || true
    fi
}

# ~/.hoarder and the 1.0-era Application Support folder. Callers check
# hoarder_migration_complete first.
hoarder_remove_data() {
    local p
    for p in "$OLD_DATA_DIR" "$OLD_APP_SUPPORT"; do
        if [[ -e "$p" ]]; then
            rm -rf "$p" && ok "removed $p"
        fi
    done
}

# Every Keychain item of service $1 (one per Secret).
purge_keychain() {
    local service="$1" n=0
    if [[ "$IS_MAC" != "1" ]]; then return; fi
    while security delete-generic-password -s "$service" >/dev/null 2>&1; do
        n=$((n + 1))
        if [[ "$n" -ge 1000 ]]; then break; fi
    done
    if [[ "$n" -gt 0 ]]; then ok "deleted $n Keychain item(s) of service \"$service\""; fi
}

hoarder_purge_keychain() { purge_keychain "$OLD_KEYCHAIN_SERVICE"; }

# The old self-signed signing identity (certificate + private key).
hoarder_remove_cert() {
    local n=0
    if [[ "$IS_MAC" != "1" ]]; then return; fi
    while security find-certificate -c "$OLD_CERT" >/dev/null 2>&1 && [[ "$n" -lt 5 ]]; do
        security delete-identity -c "$OLD_CERT" >/dev/null 2>&1 \
            || security delete-certificate -c "$OLD_CERT" >/dev/null 2>&1 \
            || break
        n=$((n + 1))
    done
    if [[ "$n" -gt 0 ]]; then ok "deleted the \"$OLD_CERT\" certificate"; fi
    if security find-certificate -c "$OLD_CERT" >/dev/null 2>&1; then
        warn "the \"$OLD_CERT\" certificate is still in the keychain — delete it in Keychain Access"
    fi
}
