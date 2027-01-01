profile=$0
log=$1
foreign=$2
session=shared
authenticated=0
options='[{"optionId":"allow","name":"Allow once","kind":"allow_once"},{"optionId":"deny","name":"Reject","kind":"reject_once"}]'

reply() {
    printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$1" "$2"
}

update() {
    printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"%s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"%s"}}}}\n' "$session" "$1"
}

permission() {
    printf '{"jsonrpc":"2.0","id":"%s","method":"session/request_permission","params":{"sessionId":"%s","toolCall":{"toolCallId":"tool","title":"Fixture decision"},"options":%s}}\n' "$1" "$session" "$options"
}

terminal() {
    printf '{"jsonrpc":"2.0","id":"%s","method":"terminal/%s","params":{"sessionId":"%s","terminalId":"%s"}}\n' "$1" "$2" "$session" "$3"
}

while IFS= read -r line; do
    printf '%s\n' "$line" >> "$log"
    id=null
    if [[ $line =~ \"id\":([0-9]+) ]]; then
        id=$BASH_REMATCH
        id=$(printf '%s' "$id" | cut -d ':' -f 2)
    fi
    case "$line" in
        *'"method":"initialize"'*)
            if [[ $profile == cli ]]; then
                printf 'A non-ACP program\n'
            elif [[ $profile == unsupported ]]; then
                reply "$id" '{"protocolVersion":2}'
            elif [[ $profile == no-load ]]; then
                reply "$id" '{"protocolVersion":1,"agentCapabilities":{"loadSession":false},"authMethods":[]}'
            elif [[ $profile == auth ]]; then
                reply "$id" '{"protocolVersion":1,"authMethods":[{"id":"api","name":"API"},{"id":"shell","name":"Terminal","type":"terminal"}]}'
            else
                reply "$id" '{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"sessionCapabilities":{"close":{}}},"authMethods":[]}'
            fi
            ;;
        *'"method":"session/new"'*)
            if [[ $profile == auth && $authenticated == 0 ]]; then
                printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32000,"message":"Authentication required"}}\n' "$id"
            else
                reply "$id" '{"sessionId":"shared","configOptions":[{"type":"select","id":"mode","name":"Mode","currentValue":"ask","options":[{"value":"ask","name":"Ask"},{"value":"edit","name":"Edit"}]}]}'
            fi
            ;;
        *'"method":"authenticate"'*'"methodId":"api"'*)
            authenticated=1
            reply "$id" '{}'
            ;;
        *'"method":"session/load"'*)
            update replay
            reply "$id" '{}'
            ;;
        *'"method":"session/set_config_option"'*)
            reply "$id" '{"configOptions":[{"type":"select","id":"mode","name":"Mode","currentValue":"edit","options":[{"value":"ask","name":"Ask"},{"value":"edit","name":"Edit"}]}]}'
            ;;
        *'"method":"session/close"'*)
            reply "$id" '{}'
            exit 0
            ;;
        *'"method":"session/prompt"'*)
            prompt_id=$id
            case "$line" in
                *disconnect*)
                    permission open
                    exit 0
                    ;;
                *decide*)
                    permission open
                    ;;
                *task*)
                    printf '{"jsonrpc":"2.0","id":"create","method":"terminal/create","params":{"sessionId":"shared","command":"bash","args":["-c","printf 路ab; sleep 60"],"outputByteLimit":3}}\n'
                    ;;
                *foreign*)
                    terminal foreign output "$foreign"
                    ;;
                *too-large*)
                    printf '%1024s\n' ''
                    ;;
                *)
                    update "$profile"
                    reply "$prompt_id" '{"stopReason":"end_turn"}'
                    ;;
            esac
            ;;
        *'"id":"create"'*)
            if [[ $line =~ \"terminalId\":\"([a-z0-9-]+)\" ]]; then
                terminal_id=$BASH_REMATCH
                terminal_id=$(printf '%s' "$terminal_id" | cut -d '"' -f 4)
                terminal wait wait_for_exit "$terminal_id"
                terminal output output "$terminal_id"
            else
                update denied
                reply "$prompt_id" '{"stopReason":"end_turn"}'
            fi
            ;;
        *'"id":"output"'*)
            if [[ $line == *'"output":"ab"'* ]]; then
                permission kill
            else
                sleep 0.02
                terminal output output "$terminal_id"
            fi
            ;;
        *'"id":"kill"'*'"optionId":"allow"'*)
            terminal stopped kill "$terminal_id"
            ;;
        *'"id":"stopped"'*)
            terminal after output "$terminal_id"
            ;;
        *'"id":"after"'*)
            terminal release release "$terminal_id"
            ;;
        *'"id":"release"'*)
            terminal invalid output "$terminal_id"
            ;;
        *'"id":"invalid"'*'"code":-32602'*|*'"code":-32602'*'"id":"invalid"'*)
            update released
            reply "$prompt_id" '{"stopReason":"end_turn"}'
            ;;
        *'"id":"foreign"'*'"code":-32602'*|*'"code":-32602'*'"id":"foreign"'*)
            update foreign-denied
            reply "$prompt_id" '{"stopReason":"end_turn"}'
            ;;
        *'"method":"session/cancel"'*)
            ;;
        *'"id":"open"'*'"outcome":"cancelled"'*)
            update late
            reply "$prompt_id" '{"stopReason":"cancelled"}'
            ;;
    esac
done
