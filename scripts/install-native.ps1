# Bootstrap the separate Windows application from a published, verified build.
# Run this complete file from a trusted checkout. It never uses the Herdr installer.
[CmdletBinding()]
param(
    [ValidatePattern('^v?[0-9]+\.[0-9]+\.[0-9]+$')]
    [string] $Version,
    [switch] $Now
)
$ErrorActionPreference = 'Stop'
$repository = 'verf1x/herdr-app'
$architecture = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture
$cpu = switch ($architecture.ToString()) {
    'X64' { 'x64' }
    'Arm64' { 'arm64' }
    default { throw 'Herdr Desktop requires 64-bit Windows on Intel, AMD or ARM.' }
}
$program = "herdr-desktop-windows-$cpu-launcher.exe"
$endpoint = 'latest'
if ($Version) {
    $expected = 'v' + $Version.TrimStart('v')
    $endpoint = "tags/$expected"
}
$github = @(Get-Command -CommandType Application -Name gh.exe)[0].Source
$curl = @(Get-Command -CommandType Application -Name curl.exe)[0].Source
$metadata = & $github api --hostname github.com "repos/$repository/releases/$endpoint"
if ($LASTEXITCODE -ne 0) { throw 'Could not read the release.' }
$release = $metadata | ConvertFrom-Json
$tag = [string]$release.tag_name
if ($tag -cnotmatch '\Av[0-9]+\.[0-9]+\.[0-9]+\z' -or
    $release.draft -or $release.prerelease -or
    ($Version -and $tag -cne $expected)) {
    throw 'The requested release is unavailable.'
}
$assets = @($release.assets | Where-Object { $_.name -ceq $program })
if ($assets.Count -ne 1 -or $assets[0].digest -cnotmatch '\Asha256:[0-9a-f]{64}\z') {
    throw 'Missing launcher digest for this CPU.'
}
$digest = $assets[0].digest.Substring(7)
$directory = Join-Path ([System.IO.Path]::GetTempPath()) ([System.IO.Path]::GetRandomFileName())
$launcher = Join-Path $directory $program
$null = New-Item -ItemType Directory -Path $directory
try {
    $download = "https://github.com/$repository/releases/download/$tag/$program"
    $options = @('-q', '--fail', '--silent', '--show-error', '--location', '--proto', '=https',
        '--proto-redir', '=https', '--connect-timeout', '10', '--max-time', '180',
        '--max-filesize', '67108864', '--output', $launcher)
    & $curl @options $download
    if ($LASTEXITCODE -ne 0) { throw 'Launcher download failed.' }
    if ((Get-FileHash -LiteralPath $launcher -Algorithm SHA256).Hash -ne $digest) {
        throw 'Launcher digest mismatch.'
    }
    $proof = @('attestation', 'verify', $launcher, '--hostname', 'github.com', '--repo',
        $repository, '--deny-self-hosted-runners', '--signer-workflow',
        "$repository/.github/workflows/release.yml", '--source-ref', "refs/tags/$tag")
    & $github @proof
    if ($LASTEXITCODE -ne 0) { throw 'Launcher provenance verification failed.' }
    if ((Get-FileHash -LiteralPath $launcher -Algorithm SHA256).Hash -ne $digest) {
        throw 'The launcher changed during verification.'
    }
    $operation = @('install')
    if ($Version) { $operation += @('--version', $tag) }
    if ($Now) { $operation += '--now' }
    & $launcher @operation
    if ($LASTEXITCODE -ne 0) { throw 'Herdr Desktop installation failed.' }
} finally {
    [System.IO.File]::Delete($launcher)
    [System.IO.Directory]::Delete($directory)
}
