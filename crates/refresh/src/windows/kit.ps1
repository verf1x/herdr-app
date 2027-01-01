# The optional panels resolve this command under HERDR_KIT_STATE.
$ErrorActionPreference = 'Stop'
$root = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..\..\..'))
if ([IO.File]::ReadAllText((Join-Path $root 'identity')) -cne "dev.herdr-desktop.desk`n1`n") {
    throw 'Invalid Herdr Desktop installation.'
}
$digest = [System.IO.File]::ReadAllText((Join-Path $root 'current'))
if ($digest -cnotmatch '\A[0-9a-fA-F]{64}\z') { throw 'Invalid Herdr Desktop installation.' }
$previous = $env:HERDR_NATIVE_HOME
try {
    $env:HERDR_NATIVE_HOME = Join-Path $root 'data\engine'
    & (Join-Path $root "versions\$digest\bin\herdr-native-engine.exe") kit @args
} finally {
    $env:HERDR_NATIVE_HOME = $previous
}
exit $LASTEXITCODE
