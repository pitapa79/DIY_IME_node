param(
 [Parameter(Mandatory)][string]$Producer,
 [Parameter(Mandatory)][string]$RuntimeDll,
 [Parameter(Mandatory)][string]$Wasm,
 [Parameter(Mandatory)][string]$OfficialWasm,
 [Parameter(Mandatory)][string]$Probe,
 [Parameter(Mandatory)][string]$SourceCommit,
 [Parameter(Mandatory)][string]$Output
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$root = Split-Path $PSScriptRoot -Parent
# This list is the independent distribution approval from #129.
$approved = @(
 'experimental.flow-branch', 'experimental.flow-input-select',
 'experimental.text-compare', 'experimental.text-kana-width',
 'experimental.text-mapping', 'experimental.text-regex-replace',
 'experimental.text-regex-search', 'experimental.text-unicode-normalize'
)
$guest = Get-Content -LiteralPath (Join-Path $root 'src/guest.rs') -Raw
$development = @([regex]::Matches($guest, '#\[cfg\(feature = "opt-in-nodes"\)\]\s+\("([^"]+)", 1\)') | ForEach-Object { $_.Groups[1].Value })
if ($development.Count -ne 31 -or @($development | Sort-Object -Unique).Count -ne 31 -or @($development | Where-Object { $_ -cin $approved }).Count) {
 throw 'Development-only Wasm inventory differs'
}
$baseline = Get-Content -LiteralPath (Join-Path $root 'docs/legacy-node-inventory.json') -Raw | ConvertFrom-Json -Depth 100
$bundled = @($baseline.nodes | Where-Object { $_.registered -and $_.classification -ne 'system' })
if ($bundled.Count -ne 48) { throw 'Bundled inventory differs' }

function Get-Hash([string]$File) {
 (Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Assert-Definition($Actual, $Expected, [string]$Kind) {
 $actualJson = [System.Text.Json.Nodes.JsonNode]::Parse((ConvertTo-Json $Actual -Depth 100 -Compress))
 $expectedJson = [System.Text.Json.Nodes.JsonNode]::Parse((ConvertTo-Json $Expected -Depth 100 -Compress))
 if (-not [System.Text.Json.Nodes.JsonNode]::DeepEquals($actualJson, $expectedJson)) {
  throw "Definition mismatch for $Kind"
 }
}

$stage = Join-Path $root ('target/optional-probes/' + [guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($stage) | Out-Null
function Describe([string]$Module, [string[]]$Kinds, [string]$Batch) {
 $requests = @($Kinds | ForEach-Object {
  @{apiVersion=1; node=@{kind=$_;version=1}; operation=@{method='describe'}}
 })
 $request = Join-Path $stage "$Batch.json"
 [IO.File]::WriteAllText($request, (ConvertTo-Json -InputObject $requests -Depth 8 -Compress), [Text.UTF8Encoding]::new($false))
 $output = & $Probe $RuntimeDll $Module $request 2> (Join-Path $stage "$Batch-stderr.txt")
 if ($LASTEXITCODE -ne 0) { throw "Wasm probe failed for $Batch" }
 $replies = ConvertFrom-Json -InputObject ($output -join [Environment]::NewLine) -Depth 100 -NoEnumerate
 if ($replies.Count -ne $Kinds.Count) { throw "Unexpected reply count for $Batch" }
 return ,$replies
}

$moduleHash = Get-Hash $Wasm
$officialHash = Get-Hash $OfficialWasm
if ($moduleHash -ceq $officialHash) { throw 'Optional and bundled modules must differ' }
$moduleLength = (Get-Item -LiteralPath $Wasm).Length
$describeOptional = Describe $Wasm $approved 'adopted'
$describeOfficial = Describe $OfficialWasm ($approved + $development) 'excluded-bundled'
$describeExcluded = Describe $Wasm $development 'excluded-optional'
foreach ($reply in @($describeOfficial) + @($describeExcluded)) {
 if ($reply.ok -or $reply.error.code -cne 'unknown-kind') { throw 'An excluded kind was visible in Wasm' }
}
$describeBundled = Describe $Wasm @($bundled.definition.kind) 'bundled-in-optional'
for ($i=0; $i -lt $bundled.Count; $i++) {
 if (-not $describeBundled[$i].ok) { throw 'Optional module could not describe bundled kind' }
 Assert-Definition $describeBundled[$i].data $bundled[$i].definition $bundled[$i].definition.kind
}
if ((Get-Hash $Wasm) -cne $moduleHash) { throw 'Optional module changed after Wasm proof' }
& $Producer $Wasm $moduleHash $SourceCommit $Output --adopted-optional
if ($LASTEXITCODE -ne 0) { throw 'Optional package producer failed' }
$indexPath = Join-Path $Output 'optional-index.json'
$index = Get-Content -LiteralPath $indexPath -Raw | ConvertFrom-Json -Depth 100
if ($index.formatVersion -ne 1 -or $index.source.repository -cne 'pitapa79/DIY_IME_node' -or
    $index.source.commit -cne $SourceCommit -or $index.module.sha256 -cne $moduleHash -or
    $index.module.bytes -ne $moduleLength -or $index.module.guestApiVersion -ne 1 -or $index.packages.Count -ne 8) {
 throw 'Optional source/module inventory differs'
}
foreach ($pair in @(@('Cargo.lock','cargoLockSha256'),@('migration-provenance.json','migrationProvenanceSha256'),@('docs/legacy-node-inventory.json','inventorySha256'))) {
 if ((Get-Hash (Join-Path $root $pair[0])) -cne $index.source.($pair[1])) { throw 'Optional source digest mismatch' }
}
$total = 0L
$files = @($indexPath)
for ($i=0; $i -lt $approved.Count; $i++) {
 $kind = $approved[$i]
 $entry = @($index.packages | Where-Object { $_.kind -ceq $kind })
 if ($entry.Count -ne 1 -or $entry[0].file -cne "$kind.diynode" -or
     $entry[0].packageId -cne "official.$kind" -or $entry[0].nodeVersion -ne 1 -or
     $entry[0].classification -cne 'primitive' -or $entry[0].status -cne 'adopted') {
  throw "Optional inventory mismatch for $kind"
 }
 $path = Join-Path $Output $entry[0].file
 $files += $path
 $bytes = [IO.File]::ReadAllBytes($path)
 if ($bytes.Length -ne $entry[0].bytes -or (Get-Hash $path) -cne $entry[0].sha256 -or
     $bytes.Length -lt 24 -or [Text.Encoding]::ASCII.GetString($bytes,0,8) -cne 'DIY2NODE' -or
     [BitConverter]::ToUInt32($bytes,8) -ne 1) { throw "Invalid package digest/header for $kind" }
 $manifestLength = [BitConverter]::ToUInt32($bytes,12)
 $embeddedLength = [BitConverter]::ToUInt64($bytes,16)
 if ($manifestLength -gt 1048576 -or $embeddedLength -ne $moduleLength -or
     24L + $manifestLength + $embeddedLength -ne $bytes.Length) { throw "Invalid bounded framing for $kind" }
 $manifest = [Text.Encoding]::UTF8.GetString($bytes,24,$manifestLength) | ConvertFrom-Json -Depth 100
 if ($manifest.packageId -cne "official.$kind" -or $manifest.version -cne "0.1.0+g$SourceCommit" -or
     $manifest.runtime -cne 'wasm32' -or $manifest.guestApiVersion -ne 1 -or $manifest.moduleSha256 -cne $moduleHash -or
     $manifest.capabilities -isnot [array] -or $manifest.capabilities.Count -ne 0 -or
     -not $describeOptional[$i].ok -or $describeOptional[$i].data.kind -cne $kind -or
     $describeOptional[$i].data.version -ne 1) { throw "Optional metadata or authority mismatch for $kind" }
 Assert-Definition $manifest.node $describeOptional[$i].data $kind
 $stream = [IO.MemoryStream]::new($bytes,24+$manifestLength,[int]$embeddedLength,$false)
 try { $embeddedHash = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream)).ToLowerInvariant() }
 finally { $stream.Dispose() }
 if ($embeddedHash -cne $moduleHash) { throw "Wrong embedded module for $kind" }
 $total += $bytes.Length
}
if ($total -ne $index.packageBytes -or $total -gt 536870912 -or @(Get-ChildItem -LiteralPath $Output -Force).Count -ne 9) {
 throw 'Optional distribution file set or aggregate size mismatch'
}
$before = @($files | ForEach-Object { Get-Hash $_ })
& $Producer $Wasm $moduleHash $SourceCommit $Output --adopted-optional 2> (Join-Path $stage 'collision.txt')
if ($LASTEXITCODE -eq 0 -or (Compare-Object $before @($files | ForEach-Object { Get-Hash $_ }) -SyncWindow 0)) {
 throw 'Existing optional output was overwritten'
}
if ((Get-Hash $OfficialWasm) -cne $officialHash) { throw 'Optional publication modified the bundled module' }
$global:LASTEXITCODE = 0
Write-Output "Optional packages: 8 exact Wasm definitions, 31 experimental exclusions, 48 bundled definitions, framing, digests, empty capabilities, and no-overwrite passed."
