# Flare shell integration for fish, run by --init-command after the user's config: reports the
# folder (OSC 7, file:///path, percent-encoded, no host: an empty host is always this machine, even
# after the Mac is renamed) before every prompt. The user's files are never changed.
function __flare_osc7 --on-event fish_prompt
    printf '\e]7;file://%s\e\\' (string replace -a -- %2F / (string escape --style=url -- $PWD))
end

# A restored tab that hosted an agent: a Claude session id Flare has checked, or codex:last /
# agy:last / claude:new (a new blank Claude). Run once, here, after the user's config has set
# PATH; then the prompt comes as usual. A switch: in front of the id adds --allow-account-switch
# (rule 1543).
if set -q FLARE_RESUME_ID
    set -l r $FLARE_RESUME_ID
    set -e FLARE_RESUME_ID
    set -l sw
    if string match -q -- 'switch:*' $r
        set r (string replace -- switch: '' $r)
        set sw --allow-account-switch
    end
    switch $r
        case codex:last
            codex resume --last
        case agy:last
            agy -c
        case claude:new
            claude
        case claude:login
            claude auth login
        case codex:login
            codex login
        case claude:first
            # A new Claude tab asked for with a first message (rule 1827): both values are free text, so they are only
            # ever whole arguments, the message after `--`. fish splits no variable on its spaces or line breaks.
            set -l a
            set -q FLARE_FIRST_NAME; and set a "--remote-control=$FLARE_FIRST_NAME"
            set -q FLARE_FIRST_MESSAGE; and set a $a -- "$FLARE_FIRST_MESSAGE"
            set -e FLARE_FIRST_NAME
            set -e FLARE_FIRST_MESSAGE
            claude $a
        case 'claude:fork:*'
            # "Fork session": a new session that starts as a copy of the checked id behind the mark.
            if string match -qr -- '^claude:fork:[0-9A-Fa-f][0-9A-Fa-f-]*$' $r
                claude --resume (string replace -- claude:fork: '' $r) --fork-session
            end
        case '*'
            if string match -qr -- '^[0-9A-Fa-f][0-9A-Fa-f-]*$' $r
                claude --resume $r $sw
            end
    end
end
