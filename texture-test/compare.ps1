[CmdletBinding()]
param(
    [string]$Repository = (Join-Path $PSScriptRoot '..\vodka'),
    [string]$Before = '6a4f304a73eb96a7ba3504a956ec93f4d6527614',
    [string]$After = 'd6b787beaa4ec10c75f360fa876ecd2af875e08e'
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$repo = (Resolve-Path -LiteralPath $Repository).Path
$scratch = Join-Path $PSScriptRoot 'subject'
$source = 'crates/larp-gpu/src/mips.rs'
$tests = 'crates/larp-gpu/src/mips/allocation_tests.rs'
$events = 'crates/larp-gpu/src/texevents.rs'
$utf8 = [System.Text.UTF8Encoding]::new($false)
function Export-ProbeArchive([string]$revision, [string[]]$paths) {
    $archive = Join-Path $PSScriptRoot 'subject.tar'
    git -C $repo -c core.autocrlf=false archive --format=tar "--output=$archive" $revision -- @paths
    if ($LASTEXITCODE) { throw 'git archive failed' }
    tar -xf $archive -C $scratch
    if ($LASTEXITCODE) { throw 'archive extraction failed' }
}
$changed = @(git -C $repo diff --name-only $Before $After)
if ($LASTEXITCODE -or ($changed -join '|') -ne "$source|$tests") { throw 'Expected only the mip implementation and its regression test to differ' }
if (Test-Path -LiteralPath $scratch) {
    if (!(Test-Path -LiteralPath "$scratch/.mip-probe")) { throw 'Refusing to overwrite an unrelated folder' }
} else {
    New-Item -ItemType Directory -Path $scratch | Out-Null
    New-Item -ItemType File -Path "$scratch/.mip-probe" | Out-Null
}
# The same test suite and helper exercise both original implementations.
Export-ProbeArchive $After @()
[IO.File]::AppendAllText("$scratch/$events", @'

#[cfg(test)]
pub(crate) fn for_mip_probe(shape: &Shape) -> Arc<Hosted> {
    let desc = crate::resource::placed_host_desc(&shape.desc).unwrap();
    Arc::new(Hosted::described(desc, shape.desc, MIP_HANDLE))
}
'@, $utf8)
[IO.File]::AppendAllText("$scratch/$tests", "`n" + [IO.File]::ReadAllText("$PSScriptRoot/probe.rs"), $utf8)
$case = 'mips::allocation_tests::full_read_repairs_an_incomplete_initial_texture_at_the_expected_base'
$probe = 'mips::allocation_tests::cpu_mip_probe'
$cargo = @('test', '--offline', '--locked', '-p', 'larp-gpu', '--lib')
$report = @('VODKA | 64 x 64 RGBA8 | SW_64KB_S | CPU simulation of retained copies', 'A missing input has no known bytes. No assumed fallback colour.', '')
Push-Location -LiteralPath $scratch
try {
    foreach ($revision in @($Before, $After)) {
        Export-ProbeArchive $revision @($source)
        $blob = git -C $repo rev-parse "${revision}:$source"
        if ($LASTEXITCODE -or (git hash-object --no-filters $source) -ne $blob) { throw "Implementation differs from $revision" }
        # An archive's timestamps can be older than a preceding incremental build.
        [IO.File]::SetLastWriteTimeUtc("$scratch/$source", [DateTime]::UtcNow)
        $short = $revision.Substring(0,7)
        Write-Host "Testing $short"
        $regression = @(& cargo @cargo $case -- --exact --color never 2>&1 | ForEach-Object { "$_" })
        $status = $LASTEXITCODE
        [IO.File]::WriteAllLines("$PSScriptRoot/$short-regression.log", [string[]]$regression, $utf8)
        if ($revision -eq $Before) {
            if ($status -eq 0 -or !($regression -match 'left: \(1, 2\)') -or !($regression -match 'right: \(1, 7\)')) {
                throw "Expected the original interval regression in $short-regression.log"
            }
        } elseif ($status -ne 0 -or !($regression -match '1 passed; 0 failed')) {
            throw "Unexpected failure in $short-regression.log"
        }
        $detail = @(& cargo @cargo $probe -- --exact --nocapture --color never 2>&1 | ForEach-Object { "$_" })
        [IO.File]::WriteAllLines("$PSScriptRoot/$short-probe.log", [string[]]$detail, $utf8)
        if ($LASTEXITCODE -ne 0 -or !($detail -match '1 passed; 0 failed')) { throw "Check $short-probe.log" }
        $report += "$short | " + (($regression -match '^test result:') -replace '; 0 ignored.*$', '')
        $report += ($detail -match '^MIP ' -replace '^MIP ', '')
        $report += ''
    }
    $report += 'N = checked new bytes, R = checked retained bytes, - = no source bytes.'
    $report += 'Fresh = detiled pieces. Valid = known subresources after replaying Copy.'
    $report += 'Ranges are half-open. The requested base is mip 1, so mip 0 is excluded.'
    [IO.File]::WriteAllLines("$PSScriptRoot/results.txt", [string[]]$report, $utf8)
    $report
} finally {
    Pop-Location
}
