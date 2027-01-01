# The installed command. Resolve the version on each invocation, even after rollback.
$ErrorActionPreference = 'Stop'
$root = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\share\herdr-native'))
$digest = [System.IO.File]::ReadAllText((Join-Path $root 'current'))
if ($digest -cnotmatch '\A[0-9a-fA-F]{64}\z') { throw 'Invalid Herdr Native installation.' }
$launcher = Join-Path $root "versions\$digest\bin\herdr-native.exe"
if ($args.Count -gt 0 -and $args[0] -eq 'remove') {
    # The executable inside the version being removed must not be in use.
    $copy = Join-Path ([System.IO.Path]::GetTempPath()) ([System.IO.Path]::GetRandomFileName() + '.exe')
    [System.IO.File]::Copy($launcher, $copy, $false)
    try { & $copy @args }
    finally { [System.IO.File]::Delete($copy) }
} else {
    & $launcher @args
}
exit $LASTEXITCODE
