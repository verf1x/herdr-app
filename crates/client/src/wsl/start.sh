# All paths and arguments are data. A failed chdir must not run the agent
# under the default drive or the distribution's root.
set -eu
[ "$WSL_DISTRO_NAME" = "$1" ] || exit 1
if [ "$4" != - ]; then
    expected=$(command -p wslpath -a -u "$4") || exit 1
    [ "${expected%/}" = "${2%/}" ] || exit 1
fi
if [ "$5" != - ]; then
    [ -x "$5/kit" ] && [ -x "$5/kit.exe" ] || {
        printf '%s\n' 'Cannot access the private Herdr Native command in WSL.' >&2
        exit 1
    }
fi
CDPATH=
cd "$2" || exit 1
PATH=$3
export PATH
shift 5
exec "$@"
