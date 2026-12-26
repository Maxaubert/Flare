# Flare shell integration for zsh: reports the folder (OSC 7, file:///path, percent-encoded)
# before every prompt, so the tab follows cd. No host: zsh reads HOST once at startup, and a Mac
# whose name comes from the network can be renamed mid-session; an empty host is always this machine.
__flare_osc7() {
  emulate -L zsh
  setopt no_multibyte
  local p=$PWD out= c h i
  for (( i = 1; i <= $#p; i++ )); do
    c=$p[i]
    case $c in
      ([a-zA-Z0-9/._~-]) out+=$c ;;
      (*) printf -v h '%%%02X' "'$c"; out+=$h ;;
    esac
  done
  printf '\e]7;file://%s\e\\' "$out"
}

# A new Claude tab asked for with a first message (rule 1827): FLARE_FIRST_NAME (its Remote Control name) and
# FLARE_FIRST_MESSAGE are free text, so they are only ever quoted arguments: the message comes after `--`.
__flare_first_run() {
  local n=$__flare_first_name m=$__flare_first_message
  unset __flare_first_name __flare_first_message
  set --
  if [ -n "$n" ]; then set -- "$@" "--remote-control=$n"; fi
  if [ -n "$m" ]; then set -- "$@" -- "$m"; fi
  claude "$@"
}

# A restored tab that hosted an agent: the shim kept FLARE_RESUME_ID (a Claude session id Flare has
# checked, or codex:last / agy:last / claude:new for a new blank Claude) in __flare_resume. It runs
# once, at the first prompt, so PATH is the one .zprofile and .zshrc set and `claude` is found as
# when the user types it. A switch: in front of the id adds --allow-account-switch (rule 1543).
__flare_resume_run() {
  local r=${__flare_resume-} sw=
  __flare_resume=
  case $r in (switch:*) r=${r#switch:}; sw=--allow-account-switch ;; esac
  case $r in
    (codex:last) codex resume --last ;;
    (agy:last) agy -c ;;
    (claude:new) claude ;;
    (claude:login) claude auth login ;;
    (codex:login) codex login ;;
    (claude:first) __flare_first_run ;;
    # "Fork session": a new session that starts as a copy of the checked id behind the mark.
    (claude:fork:*)
      r=${r#claude:fork:}
      if [[ -n $r && $r != -* && $r != *[^0-9A-Fa-f-]* ]]; then
        claude --resume "$r" --fork-session
      fi
      ;;
    (*)
      if [[ -n $r && $r != -* && $r != *[^0-9A-Fa-f-]* ]]; then
        claude --resume "$r" ${sw:+"$sw"}
      fi
      ;;
  esac
}

# Installed at the first prompt, after .zshrc has run, and put last, so a prompt theme that set up
# its own hooks keeps them and Flare's still runs. A restored tab's agent runs BEFORE the first
# folder report: OSC 7 says a prompt with nothing in front of it, and Flare takes a tab's agent
# (and the Claude session its resume named) back at that report, so a report sent just before
# `claude --resume` cost every restored tab its session (rule 1286). The report comes once the
# agent has exited, as after any command.
__flare_install() {
  precmd_functions=(${precmd_functions:#__flare_install})
  precmd_functions=(${precmd_functions:#__flare_osc7} __flare_osc7)
  __flare_resume_run
  __flare_osc7
}
typeset -ag precmd_functions
precmd_functions+=(__flare_install)
