# The installed command. Resolve the version on each invocation, even after rollback.
$ErrorActionPreference = 'Stop'
$root = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\share\herdr-desktop'))
if ([IO.File]::ReadAllText((Join-Path $root 'identity')) -cne "dev.herdr-desktop.desk`n1`n") {
    throw 'Invalid Herdr Desktop installation.'
}
$digest = [System.IO.File]::ReadAllText((Join-Path $root 'current'))
if ($digest -cnotmatch '\A[0-9a-fA-F]{64}\z') { throw 'Invalid Herdr Desktop installation.' }
$launcher = Join-Path $root "versions\$digest\bin\herdr-desktop.exe"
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
