param(
 [string]$Cargo = 'cargo',
 [Parameter(Mandatory)][string]$SourceCommit,
 [Parameter(Mandatory)][string]$BaselineRoot,
 [string]$RuntimeRoot,
 [string]$Output,
 [switch]$Isolated
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$baselineCommit = '0f3d6fd9c4afa4876f7c2b3e1afd4ea64b820059'
$BaselineRoot = (Resolve-Path -LiteralPath $BaselineRoot).Path

function Assert-CleanCheckout([string]$Path, [string]$Commit) {
 if ($Commit -cnotmatch '^[a-f0-9]{40}$') { throw 'Provide a complete lowercase source SHA' }
 $head = & git -C $Path rev-parse HEAD
 if ($LASTEXITCODE -ne 0 -or $head -cne $Commit) { throw "Expected checkout at $Commit" }
 $changes = & git -C $Path status --porcelain --untracked-files=normal
 if ($LASTEXITCODE -ne 0 -or $changes) { throw "Expected a clean checkout at $Commit" }
}
Assert-CleanCheckout $BaselineRoot $baselineCommit
Assert-CleanCheckout $root $SourceCommit

function Get-Hash([string]$File) {
 (Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash.ToLowerInvariant()
}
function Set-BuildMapping([string]$Workspace, [string]$Registry) {
 $env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$Workspace=source","--remap-path-prefix=$Registry=registry") -join [char]31
}
function Build-RankedDictionaryHashes([string]$BuildTarget) {
 $hashes = @{}
 foreach ($role in @('producer','consumer')) {
  $features = if ($role -eq 'producer') { 'large-dictionary-probe,producer' } else { 'large-dictionary-probe' }
  & $Cargo build --locked --release --target wasm32-unknown-unknown -p diyime2-dictionary-artifact-guest --features $features --target-dir $BuildTarget | Out-Host
  if ($LASTEXITCODE -ne 0) { throw "Ranked dictionary $role build failed" }
  $module = Join-Path $BuildTarget 'wasm32-unknown-unknown/release/diyime2_dictionary_artifact_guest.wasm'
  $hashes[$role] = Get-Hash $module
 }
 return $hashes
}
function Write-Json([string]$File, $Value) {
 [IO.File]::WriteAllText($File, (ConvertTo-Json $Value -Depth 20) + "`n", [Text.UTF8Encoding]::new($false))
}

$oldFlags = $env:RUSTFLAGS
$oldEncoded = $env:CARGO_ENCODED_RUSTFLAGS
$oldWorker = $env:DIYIME2_ISOLATION_PROBE
$oldProbe = $env:DIYIME2_WASM_PROBE
Push-Location $root
try {
 $compiler = @(& rustc -Vv)
 if ($LASTEXITCODE -ne 0 -or $compiler[0] -notmatch '^rustc 1\.90\.0 ') { throw 'Optional build requires Rust 1.90.0' }
 $projects = & $Cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
 if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata unavailable' }
 $target = $projects.target_directory
 $officialTarget = Join-Path $target 'official-build'
 $optionalTarget = Join-Path $target 'adopted-optional-build'
 $baselineTarget = Join-Path $target 'adopted-optional-baseline'
 $relativeWasm = 'wasm32-unknown-unknown/release/diy_ime2_nodes.wasm'
 if (-not $Output) { $Output = Join-Path $target "optional-nodes-$SourceCommit" }
 $Output = [IO.Path]::GetFullPath($Output)
 if (Test-Path -LiteralPath $Output) { throw 'Output already exists; choose a fresh output directory' }
 $parent = Split-Path $Output -Parent
 [IO.Directory]::CreateDirectory($parent) | Out-Null
 $staged = Join-Path $parent ('.optional-nodes-' + [guid]::NewGuid().ToString('N'))
 if (-not $RuntimeRoot) { $RuntimeRoot = Join-Path $root 'target/tools/wasmtime50' }
 $archive = Join-Path $RuntimeRoot 'wasmtime-v50.0.1-x86_64-windows-c-api.zip'
 if (-not (Test-Path -LiteralPath $archive)) {
  [IO.Directory]::CreateDirectory($RuntimeRoot) | Out-Null
  Invoke-WebRequest -Uri 'https://github.com/bytecodealliance/wasmtime/releases/download/v50.0.1/wasmtime-v50.0.1-x86_64-windows-c-api.zip' -OutFile $archive
 }
 if ((Get-Hash $archive) -cne '8b461d9dc12b076d0414b1023433bbb2dc08d3b1c0f0a156853ede35f0147802') { throw 'Pinned Wasmtime archive hash mismatch' }
 $dll = Join-Path $RuntimeRoot 'wasmtime-v50.0.1-x86_64-windows-c-api/lib/wasmtime.dll'
 if (-not (Test-Path -LiteralPath $dll)) { Expand-Archive -LiteralPath $archive -DestinationPath $RuntimeRoot }
 $cargoRegistry = if ($env:CARGO_HOME) { Join-Path $env:CARGO_HOME 'registry' } else { Join-Path $env:USERPROFILE '.cargo/registry' }
 $cargoRegistry = [IO.Path]::GetFullPath($cargoRegistry)
 $env:RUSTFLAGS = $null

 Set-BuildMapping $BaselineRoot $cargoRegistry
 Push-Location $BaselineRoot
 try {
  & $Cargo build --locked --release --lib --target wasm32-unknown-unknown --target-dir $baselineTarget
  if ($LASTEXITCODE -ne 0) { throw 'Pinned bundled baseline build failed' }
  $rankedBaseline = Build-RankedDictionaryHashes $baselineTarget
 } finally { Pop-Location }
 Set-BuildMapping $root $cargoRegistry
 & $Cargo build --locked --release --lib --target wasm32-unknown-unknown --target-dir $officialTarget
 if ($LASTEXITCODE -ne 0) { throw 'Current bundled Wasm build failed' }
 $official = Join-Path $officialTarget $relativeWasm
 $officialHash = Get-Hash $official
 if ($officialHash -cne (Get-Hash (Join-Path $baselineTarget $relativeWasm))) {
  throw 'Bundled Wasm bytes differ from the pinned pre-change build'
 }
 $ranked = Build-RankedDictionaryHashes $officialTarget
 foreach ($role in @('producer','consumer')) {
  if ($ranked[$role] -cne $rankedBaseline[$role]) {
   throw "Ranked dictionary $role Wasm bytes differ from the pinned pre-change build"
  }
 }

 & $Cargo build --locked --release --lib --target wasm32-unknown-unknown --features adopted-optional --target-dir $optionalTarget
 if ($LASTEXITCODE -ne 0) { throw 'Optional Wasm build failed' }
 & $Cargo build --locked --release --example official_packages --features adopted-optional --target-dir $optionalTarget
 if ($LASTEXITCODE -ne 0) { throw 'Optional package producer build failed' }
 & $Cargo build --locked --example wasm_runtime_probe --target-dir $officialTarget
 if ($LASTEXITCODE -ne 0) { throw 'Wasm probe build failed' }
 $probe = Join-Path $officialTarget 'debug/examples/wasm_runtime_probe.exe'
 if ($Isolated) {
  & $Cargo build --locked --example appcontainer_worker_probe --target-dir $officialTarget
  if ($LASTEXITCODE -ne 0) { throw 'Isolated Wasm probe build failed' }
  $env:DIYIME2_ISOLATION_PROBE = Join-Path $officialTarget 'debug/examples/appcontainer_worker_probe.exe'
  $env:DIYIME2_WASM_PROBE = $probe
  $probe = Join-Path $PSScriptRoot 'invoke-isolated-probe.ps1'
 }
 $wasm = Join-Path $optionalTarget $relativeWasm
 $producer = Join-Path $optionalTarget 'release/examples/official_packages.exe'
 $strings = [Text.Encoding]::UTF8.GetString([IO.File]::ReadAllBytes($wasm)).ToLowerInvariant()
 foreach ($privatePath in @($root,$cargoRegistry)) {
  if ($strings.Contains($privatePath.ToLowerInvariant()) -or $strings.Contains($privatePath.Replace('\','/').ToLowerInvariant())) {
   throw 'Optional Wasm contains an unremapped build path'
  }
 }
 & "$PSScriptRoot/check-optional-packages.ps1" -Producer $producer -RuntimeDll $dll -Wasm $wasm -OfficialWasm $official -Probe $probe -SourceCommit $SourceCommit -Output $staged
 $moduleHash = Get-Hash $wasm
 & "$PSScriptRoot/check-adoption-candidates.ps1" -RuntimeDll $dll -Wasm $wasm -Probe $probe -Report (Join-Path $staged 'adoption-candidates-report.json')
 if ((Get-Hash $wasm) -cne $moduleHash -or (Get-Hash $official) -cne $officialHash) {
  throw 'A proven Wasm module changed during optional packaging'
 }
 Copy-Item -LiteralPath $wasm -Destination (Join-Path $staged 'optional.wasm')

 # Match the release's normal/build Wasm dependency graph to locked Cargo metadata.
 $tree = @(& $Cargo tree --locked --target wasm32-unknown-unknown --features adopted-optional --edges normal,build --prefix none --format '{p}')
 if ($LASTEXITCODE -ne 0) { throw 'Optional dependency graph unavailable' }
 $metadata = & $Cargo metadata --locked --format-version 1 --filter-platform wasm32-unknown-unknown --features adopted-optional | ConvertFrom-Json -Depth 100
 if ($LASTEXITCODE -ne 0) { throw 'Optional dependency metadata unavailable' }
 $labels = @($tree | ForEach-Object { $_ -replace ' \((?:proc-macro|\*)\)', '' } | Sort-Object -Unique)
 $notices = Join-Path $staged 'notices'
 [IO.Directory]::CreateDirectory($notices) | Out-Null
 $licenseProof = @(foreach ($package in ($metadata.packages | Where-Object { $_.source -and "$($_.name) v$($_.version)" -cin $labels } | Sort-Object name,version)) {
  if ($package.source -cne 'registry+https://github.com/rust-lang/crates.io-index' -or -not $package.license) {
   throw "Unexpected source or missing license for $($package.name)"
  }
  $crateRoot = Split-Path $package.manifest_path -Parent
  $terms = @(Get-ChildItem -LiteralPath $crateRoot -File | Where-Object { $_.Name -match '^(LICENSE|COPYING|COPYRIGHT|NOTICE|UNLICENSE)([._-]|$)' } | Sort-Object Name)
  if (-not $terms.Count -or ($package.license -match 'Unicode-3.0' -and $terms.Name -notcontains 'LICENSE-UNICODE')) {
   throw "License or Unicode notice files missing for $($package.name)"
  }
  $crateDirectory = Join-Path $notices "$($package.name)-$($package.version)"
  [IO.Directory]::CreateDirectory($crateDirectory) | Out-Null
  $records = @(foreach ($term in $terms) {
   $destination = Join-Path $crateDirectory $term.Name
   Copy-Item -LiteralPath $term.FullName -Destination $destination
   @{file=$term.Name;sha256=(Get-Hash $destination)}
  })
  @{crate=$package.name;version=$package.version;license=$package.license;source=$package.source;files=$records}
 })
 $resolved = @($licenseProof | ForEach-Object { "$($_.crate) v$($_.version)" })
 $externalLabels = @($labels | Where-Object { $_ -match '^[a-zA-Z0-9_-]+ v\S+$' })
 if (Compare-Object $externalLabels $resolved) { throw 'Notices do not cover the Wasm dependency graph' }
 foreach ($crate in @('regex','regex-automata','regex-syntax','aho-corasick','memchr','unicode-normalization','tinyvec')) {
  if ($crate -cnotin @($licenseProof.crate)) { throw "Required optional notice missing: $crate" }
 }
 if ('unicode-segmentation' -cin @($licenseProof.crate)) { throw 'Development-only dependency leaked into the optional build' }
 $noticeIndex = Join-Path $notices 'provenance.json'
 Write-Json $noticeIndex @{formatVersion=1;dependencies=$licenseProof}

 $receipt = @{
  formatVersion=1;sourceRepository='pitapa79/DIY_IME_node';sourceCommit=$SourceCommit
  rustc=$compiler;target='wasm32-unknown-unknown';profile='release';features=@('adopted-optional')
  pathRemapping=@('workspace=source','cargo-registry=registry')
  cargoLockSha256=(Get-Hash (Join-Path $root 'Cargo.lock'))
  moduleSha256=$moduleHash;moduleBytes=(Get-Item -LiteralPath $wasm).Length
  indexSha256=(Get-Hash (Join-Path $staged 'optional-index.json'));producerSha256=(Get-Hash $producer)
  noticesSha256=(Get-Hash $noticeIndex);boundaryReportSha256=(Get-Hash (Join-Path $staged 'adoption-candidates-report.json'))
  bundledBaselineCommit=$baselineCommit;bundledModuleSha256=$officialHash
  rankedDictionaryWasmSha256=$ranked
  actualDefinitionProof=8;excludedDevelopmentKinds=31;isolatedProof=[bool]$Isolated
 }
 Write-Json (Join-Path $staged 'build-receipt.json') $receipt
 # Publish the complete verified directory on the same volume, refusing collisions.
 [IO.Directory]::Move($staged, $Output)
 Write-Output "Optional distribution and source receipt verified: $Output"
} finally {
 $env:RUSTFLAGS = $oldFlags
 $env:CARGO_ENCODED_RUSTFLAGS = $oldEncoded
 $env:DIYIME2_ISOLATION_PROBE = $oldWorker
 $env:DIYIME2_WASM_PROBE = $oldProbe
 Pop-Location
}
