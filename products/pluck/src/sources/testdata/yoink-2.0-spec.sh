#!/bin/sh
# A fixture `yoink` for Pluck's tests: Yoink 2.0.0's CLI contract
# (docs/plans/yoink-2.0.md, Design 8), written before 2.0.0 was built and
# checked against the real 2.0.0 on 2026-11-23 (its `ls --json`, `reveal`,
# `gen`, `store status --json` and `store seal --check --json`, and its
# exit-3 lines, in a scratch HOME). JSON on stdout; exit 0 ok, 1 not found,
# 2 usage, 3 locked or no key. Yoink 2.0.1 (docs/plans/passwords-drilldown.md,
# Design 2) adds `fields` to `ls --json` and `get --json`: the names of the
# non-empty fields an entry has, never their values. Tests copy it into a
# folder of their own and steer it with files next to it:
#   locked     every verb that needs the vault exits 3 (`store unlock`
#              removes it, as an unlock in a terminal would); `store status
#              --json` still answers, with "key": "locked"
#   argv.log   every call's arguments, one line each (a test checks that a
#              revealed value is never among them)
#   saved.log  what `gen --save` stored: title, username, url (never the
#              password)
#   no-fields  `ls`/`get` leave `fields` out, as Yoink 2.0.0 does
here=$(cd "$(dirname "$0")" && pwd)
printf '%s\n' "$*" >>"$here/argv.log"

GH=0d8f4c2e-1111-4a6b-9c1d-000000000001
VPN=0d8f4c2e-1111-4a6b-9c1d-000000000002
CARD=0d8f4c2e-1111-4a6b-9c1d-000000000003
NOTE=0d8f4c2e-1111-4a6b-9c1d-000000000004
ACCOUNT=db-key-0123456789ab
LOCKED="this build of yoink is not yet allowed to read the vault key from the Keychain (account $ACCOUNT); run once in a terminal: yoink store unlock"

usage() {
    echo "error: unrecognized subcommand '$1'" >&2
    exit 2
}

need_vault() {
    if [ -e "$here/locked" ]; then
        echo "yoink: $LOCKED" >&2
        exit 3
    fi
}

# `,"fields":[…]` (Yoink 2.0.1), or nothing with `no-fields` (2.0.0).
fields() {
    [ -e "$here/no-fields" ] || printf ',"fields":%s' "$1"
}

gh_json='{"category":"login","id":"'$GH'","tags":["work","code"],"title":"GitHub","updated_at":"2026-11-20T10:00:00Z","url":"https://github.com/login","username":"vgupta"'$(fields '["password","username","url","notes"]')'}'

# Work VPN and the card have no notes; the note has only its text.
list() {
    printf '%s' "[$gh_json,"
    printf '%s' '{"category":"login","id":"'$VPN'","tags":["work"],"title":"Work VPN","updated_at":"2026-11-21T09:30:00Z","url":"vpn.work.example","username":"vikram.gupta"'"$(fields '["password","username","url"]')"'},'
    printf '%s' '{"category":"card","id":"'$CARD'","tags":[],"title":"Visa card","updated_at":"2026-11-02T08:00:00Z","url":null,"username":null'"$(fields '["card.holder","card.number","card.expiry","card.cvv"]')"'},'
    printf '%s' '{"category":"note","id":"'$NOTE'","tags":[],"title":"Home wifi","updated_at":"2026-11-03T08:00:00Z","url":null,"username":null'"$(fields '["notes"]')"'}'
    printf '%s\n' ']'
}

# `gen`'s password: a fixed pattern of LENGTH characters (a test knows it),
# with no newline (Yoink prints none when stdout is not a terminal).
password_of() {
    n=$1
    unit=$2
    out=
    while [ "${#out}" -lt "$n" ]; do out="$out$unit"; done
    printf '%s' "$out" | cut -c "1-$n" | tr -d '\n'
}

case "$1" in
--version)
    echo "yoink 2.0.0"
    ;;
ls)
    [ "$2" = "--json" ] || usage "$2"
    need_vault
    list
    ;;
get)
    [ -n "$2" ] && [ "$3" = "--json" ] || usage "$2"
    need_vault
    case "$2" in
    git*) printf '%s\n' "[$gh_json]" ;;
    *)
        printf '%s\n' '[]'
        exit 1
        ;;
    esac
    ;;
reveal)
    id=$2
    [ "$3" = "--field" ] && [ -n "$4" ] || usage "$3"
    field=$4
    case "$field" in
    password | username | url | notes | card.number | card.expiry | card.cvv | card.holder) ;;
    *) usage "$field" ;;
    esac
    need_vault
    case "$id:$field" in
    "$GH:password") printf '%s' 'gh-Pa55w0rd!fixture' ;;
    "$GH:username") printf '%s' 'vgupta' ;;
    "$GH:notes") printf '%s' 'gh-recovery-codes-fixture' ;;
    "$VPN:password") printf '%s' 'vpn-s3cret-0002' ;;
    "$VPN:username") printf '%s' 'vikram.gupta' ;;
    "$CARD:card.number") printf '%s' '4111 1111 1111 1111' ;;
    "$CARD:card.holder") printf '%s' 'V GUPTA' ;;
    "$CARD:card.expiry") printf '%s' '12/29' ;;
    "$CARD:card.cvv") printf '%s' 'cvv-Q7x-fixture' ;;
    "$NOTE:notes") printf '%s' 'ssid home; key not-a-real-key' ;;
    *)
        echo "yoink: no entry $id with a $field" >&2
        exit 1
        ;;
    esac
    ;;
gen)
    shift
    length=20
    symbols=1
    save=
    user=
    url=
    while [ $# -gt 0 ]; do
        case "$1" in
        --length)
            length=$2
            shift 2
            ;;
        --no-symbols)
            symbols=0
            shift
            ;;
        --save)
            save=$2
            [ -n "$save" ] || usage --save
            shift 2
            ;;
        --username)
            user=$2
            shift 2
            ;;
        --url)
            url=$2
            shift 2
            ;;
        *) usage "$1" ;;
        esac
    done
    case "$length" in
    '' | *[!0-9]*) usage "$length" ;;
    esac
    if [ -n "$save" ]; then
        need_vault
        printf 'title=%s username=%s url=%s\n' "$save" "$user" "$url" >>"$here/saved.log"
        echo '{"id":"0d8f4c2e-1111-4a6b-9c1d-000000000009"}' >&2
    fi
    if [ "$symbols" = 1 ]; then
        password_of "$length" 'Ab3$'
    else
        password_of "$length" 'Ab3x'
    fi
    ;;
store)
    case "$2" in
    unlock)
        rm -f "$here/locked"
        echo "unlocked: this build reads the vault key (account $ACCOUNT)"
        ;;
    status)
        [ "$3" = "--json" ] || usage "$3"
        # Ermine's shape; it answers when locked too, saying so in key/error.
        if [ -e "$here/locked" ]; then
            key='"locked"'
            error="\"$LOCKED\""
            entries=null
            cipher=null
        else
            key='"ok"'
            error=null
            entries=4
            cipher='"4.20.0 community"'
        fi
        printf '%s\n' '{"account":"'$ACCOUNT'","blob":"'"$here"'/db-key.age","cipher":'"$cipher"',"data_dir":"'"$here"'","encrypted":true,"entries":'"$entries"',"error":'"$error"',"exists":true,"key":'"$key"',"key_file":null,"keystore":"keychain","legacy":null,"recipient":"age1fakerecipientnotreal0000000000000000000000000000000000000000","recovery":"sealed","sealed_to":"age1fakerecipientnotreal0000000000000000000000000000000000000000","service":"dev.dhishumb.yoink","store":"'"$here"'/vault.db"}'
        ;;
    seal)
        printf '%s\n' '{"blob":"'"$here"'/db-key.age","recipient":"age1fakerecipientnotreal0000000000000000000000000000000000000000","recovery":"sealed","sealed_to":"age1fakerecipientnotreal0000000000000000000000000000000000000000"}'
        ;;
    recover) usage recover ;;
    *) usage "$2" ;;
    esac
    ;;
*) usage "$1" ;;
esac
