# Run inside the selected distribution. Keep Windows PATH entries and
# unrelated project directories out of agent discovery.
set -eu
PATH=$HOME/.local/bin:$HOME/.claude/local:$HOME/.opencode/bin:$HOME/.kimi-code/bin:$HOME/.kilo/bin:$HOME/.bun/bin:$HOME/.volta/bin:$HOME/.npm-global/bin:$HOME/.cargo/bin:/usr/local/bin:/usr/bin:/bin
export PATH
printf '%s\0%s\0%s\0%s\0' "$WSL_DISTRO_NAME" "$HOME" "${SHELL:-/bin/sh}" "$PATH"
if [ -f /etc/wsl.conf ]; then /bin/cat /etc/wsl.conf; fi
printf '\0'
for name do
    file=$(command -v "$name") || continue
    case "$file" in /*) [ -f "$file" ] && [ -x "$file" ] || continue ;; *) continue ;; esac
    printf '%s\0%s\0' "$name" "$file"
done
