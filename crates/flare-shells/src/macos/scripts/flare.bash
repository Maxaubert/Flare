# Flare shell integration for bash, run as the --rcfile. It reads the files a login shell reads
# (/etc/profile, then the first of ~/.bash_profile, ~/.bash_login and ~/.profile), so PATH from
# /etc/paths and path_helper is set, then reports the folder before every prompt (OSC 7,
# file:///path with no host: HOSTNAME is read once at startup and goes stale when the Mac is
# renamed). The user's files are never changed. A restored tab's resume (FLARE_RESUME_ID) is taken
# out of the environment before the login files run and started at the end, with their PATH.
__flare_resume=${FLARE_RESUME_ID-}
unset FLARE_RESUME_ID
__flare_first_name=${FLARE_FIRST_NAME-}
__flare_first_message=${FLARE_FIRST_MESSAGE-}
unset FLARE_FIRST_NAME FLARE_FIRST_MESSAGE
if [ -r /etc/profile ]; then . /etc/profile; fi
if [ -r ~/.bash_profile ]; then
  . ~/.bash_profile
elif [ -r ~/.bash_login ]; then
  . ~/.bash_login
elif [ -r ~/.profile ]; then
  . ~/.profile
fi

__flare_osc7() {
  local s=$? LC_ALL=C p=$PWD out= c h i
  for (( i = 0; i < ${#p}; i++ )); do
    c=${p:i:1}
    case $c in
      [a-zA-Z0-9/._~-]) out+=$c ;;
      *) printf -v h '%d' "'$c"; printf -v h '%%%02X' $(( h & 255 )); out+=$h ;;
    esac
  done
  printf '\e]7;file://%s\e\\' "$out"
  return $s
}
PROMPT_COMMAND="__flare_osc7${PROMPT_COMMAND:+;$PROMPT_COMMAND}"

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

# A restored tab that hosted an agent: a Claude session id Flare has checked, or codex:last / agy:last,
# or claude:new (a new blank Claude). A switch: in front of the id adds --allow-account-switch (rule 1543).
__flare_resume_run() {
  local r=$__flare_resume sw=
  __flare_resume=
  case $r in switch:*) r=${r#switch:}; sw=--allow-account-switch ;; esac
  case $r in
    codex:last) codex resume --last ;;
    agy:last) agy -c ;;
    claude:new) claude ;;
    claude:login) claude auth login ;;
    codex:login) codex login ;;
    claude:first) __flare_first_run ;;
    # "Fork session": a new session that starts as a copy of the checked id behind the mark.
    claude:fork:*)
      r=${r#claude:fork:}
      if [[ -n $r && $r != -* && $r != *[^0-9A-Fa-f-]* ]]; then
        claude --resume "$r" --fork-session
      fi
      ;;
    *)
      if [[ -n $r && $r != -* && $r != *[^0-9A-Fa-f-]* ]]; then
        claude --resume "$r" ${sw:+"$sw"}
      fi
      ;;
  esac
}
__flare_resume_run
