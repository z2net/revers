mode=$1
expected_bash=$2
shift 2
[[ $BASH == "$expected_bash" && -n $BASH_VERSION ]] || exit 71
[[ $PATH == '/usr/bin:/bin' && -z ${REVERS_PROVIDER_TEST_HOST_SENTINEL+x} ]] || exit 72
[[ -z ${BASH_ENV:-}${ENV:-} ]] || exit 73
for interface in /sys/class/net/*; do
    [[ $interface == /sys/class/net/lo ]] || exit 74
done

case "$mode" in
    run|hold)
        IFS= read -r selected < /revers/input/selected.txt || exit 75
        [[ $selected == 'approved fixture input' ]] || exit 76
        if { printf 'unexpected write' >> /revers/input/selected.txt; } 2>/dev/null; then
            exit 77
        fi
        printf '%s\n' "$mode:$selected" > /revers/output/fixture-result || exit 78
        printf 'bash=%s\nversion=%s\n' "$BASH" "$BASH_VERSION"
        if [[ $mode == hold ]]; then
            printf 'hold ready\n'
            exec /usr/bin/sleep "$1"
        fi
        printf 'arg=%s\0' "$@"
        printf 'fixture-stderr\0' >&2
        exit 37
        ;;
    compile)
        [[ $1 == /* && -x $1 ]] || exit 79
        exec "$1" -O0 -g /revers/input/provider_debug.c -o /revers/output/provider_debug
        ;;
    *) exit 80 ;;
esac
