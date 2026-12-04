param(
 [Parameter(Mandatory)][string]$RuntimeDll,
 [Parameter(Mandatory)][string]$Wasm,
 [Parameter(Mandatory)][string]$Probe,
 [string]$Report
)
# Boundary checks for the 24 conditional adoption candidates (#129).
# Every case runs through the real Wasm module. A case passes when the guest
# returns either a result whose outputs match the declared ports or a
# structured refusal. A trap, fuel exhaustion, probe failure or an
# unstructured reply fails the whole check.
$ErrorActionPreference = 'Stop'
# The probe writes UTF-8; read it as UTF-8 whatever the console code page is.
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

$candidates = @(
 # Bundled basic operations
 'experimental.text-replace', 'experimental.text-split', 'experimental.text-concat',
 'experimental.text-trim', 'experimental.text-prefix', 'experimental.text-suffix',
 'experimental.text-extract', 'experimental.text-case', 'experimental.hiragana-katakana',
 'experimental.katakana-hiragana', 'experimental.whitespace-collapse', 'experimental.choice-sort',
 'experimental.choice-deduplicate', 'experimental.choice-top-n', 'experimental.choice-merge',
 'experimental.choice-threshold',
 # Opt-in candidates
 'experimental.text-unicode-normalize', 'experimental.text-kana-width', 'experimental.text-mapping',
 'experimental.text-compare', 'experimental.text-regex-search', 'experimental.text-regex-replace',
 'experimental.flow-branch', 'experimental.flow-input-select'
)

$stage = Join-Path $PSScriptRoot ('../target/adoption-probes/' + [guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($stage) | Out-Null

function Request([string]$kind, [hashtable]$operation) {
 return @{apiVersion=1; node=@{kind=$kind; version=1}; operation=$operation}
}
function Invoke-Batch([object[]]$requests, [string]$name) {
 $file = Join-Path $stage ($name + '.json')
 [IO.File]::WriteAllText($file, (ConvertTo-Json -InputObject $requests -Depth 40 -Compress), [Text.UTF8Encoding]::new($false))
 $watch = [Diagnostics.Stopwatch]::StartNew()
 $output = & $Probe $RuntimeDll $Wasm $file 2> (Join-Path $stage ($name + '-stderr.txt'))
 $watch.Stop()
 if ($LASTEXITCODE -ne 0) { throw "Wasm probe failed for $name (trap, fuel or transport): $([IO.File]::ReadAllText((Join-Path $stage ($name + '-stderr.txt'))))" }
 $parsed = ConvertFrom-Json -InputObject ($output -join [Environment]::NewLine) -Depth 40 -NoEnumerate
 if ($parsed.Count -ne $requests.Count) { throw "Unexpected Wasm reply count for $name" }
 return @{replies=$parsed; ms=$watch.Elapsed.TotalMilliseconds}
}

$unicode = 'か' + [char]0x3099 + '😀' + '👨‍👩‍👧' + 'ｶﾞ' + [char]0x3000 + "ABC`r`n" + [char]0x200D
$large = 'あ' * 4096
function TextRoot([string]$text) { return @{type='text'; text=$text} }
function Value([hashtable]$root) { return @{state='data'; packet=@{version=1; root=$root}} }
function Sample([string]$root, [string]$shape) {
 switch ($root) {
  'choice' {
   switch ($shape) {
    'empty' { return Value @{type='choice'; options=@()} }
    'unicode' { return Value @{type='choice'; options=@(
     @{value=(TextRoot $unicode); score=2.5}, @{value=(TextRoot 'かな'); score=-1}, @{value=(TextRoot 'かな')}, @{value=(TextRoot ''); score=0})} }
    'large' { return Value @{type='choice'; options=@(for ($i = 0; $i -lt 256; $i++) { @{value=(TextRoot ('候補' + $i)); score=[double]($i % 7)} })} }
   }
  }
  'sequence' {
   switch ($shape) {
    'empty' { return Value @{type='sequence'; items=@()} }
    'unicode' { return Value @{type='sequence'; items=@((TextRoot $unicode), (TextRoot ''), (TextRoot 'かな'))} }
    'large' { return Value @{type='sequence'; items=@(for ($i = 0; $i -lt 256; $i++) { TextRoot ('要素' + $i) })} }
   }
  }
  default {
   switch ($shape) {
    'empty' { return Value (TextRoot '') }
    'unicode' { return Value (TextRoot $unicode) }
    'large' { return Value (TextRoot $large) }
   }
  }
 }
}
function Wrong([string]$root) {
 if ($root -eq 'choice' -or $root -eq 'sequence') { return Value (TextRoot 'かな') }
 return Value @{type='choice'; options=@(@{value=(TextRoot 'かな'); score=1})}
}

# Ports whose value is a control setting rather than text to transform.
$controlInputs = @{'experimental.flow-branch' = @{selector='a'}}

$described = (Invoke-Batch @($candidates | ForEach-Object { Request $_ @{method='describe'} }) 'describe').replies
$summary = [Collections.Generic.List[object]]::new()
for ($n = 0; $n -lt $candidates.Count; $n++) {
 $kind = $candidates[$n]
 $definition = $described[$n]
 if (-not $definition.ok -or $definition.data.kind -cne $kind) { throw "Could not describe $kind" }
 $definition = $definition.data
 $config = $definition.defaultConfig
 $ports = @($definition.inputs | ForEach-Object { @{id=$_.port.id; root=$_.port.root; required=$_.required} })
 $outputs = @{}
 foreach ($output in $definition.outputs) { $outputs[$output.id] = $output.root }

 $requests = [Collections.Generic.List[object]]::new()
 $labels = [Collections.Generic.List[string]]::new()
 $requests.Add((Request $kind @{method='validate'; config=$config})); $labels.Add('validate-default')
 $extra = @{}; foreach ($p in $config.PSObject.Properties) { $extra[$p.Name] = $p.Value }; $extra['unknownField'] = 1
 $requests.Add((Request $kind @{method='validate'; config=$extra})); $labels.Add('validate-unknown-field')
 foreach ($shape in 'empty', 'unicode', 'large') {
  $inputs = @{}; foreach ($port in $ports) { $inputs[$port.id] = Sample $port.root $shape }
  if ($controlInputs.ContainsKey($kind)) { foreach ($entry in $controlInputs[$kind].GetEnumerator()) { $inputs[$entry.Key] = Value (TextRoot $entry.Value) } }
  $requests.Add((Request $kind @{method='execute'; config=$config; inputs=$inputs})); $labels.Add("execute-$shape")
 }
 $inputs = @{}; foreach ($port in $ports) { $inputs[$port.id] = @{state='noOutput'} }
 $requests.Add((Request $kind @{method='execute'; config=$config; inputs=$inputs})); $labels.Add('execute-no-output')
 $inputs = @{}; foreach ($port in $ports) { $inputs[$port.id] = Wrong $port.root }
 $requests.Add((Request $kind @{method='execute'; config=$config; inputs=$inputs})); $labels.Add('execute-wrong-root')
 $inputs = @{}; foreach ($port in $ports) { $inputs[$port.id] = Sample $port.root 'unicode' }
 if ($controlInputs.ContainsKey($kind)) { foreach ($entry in $controlInputs[$kind].GetEnumerator()) { $inputs[$entry.Key] = Value (TextRoot $entry.Value) } }
 $requests.Add((Request $kind @{method='execute'; config=$extra; inputs=$inputs})); $labels.Add('execute-invalid-config')

 $result = Invoke-Batch $requests.ToArray() ($kind -replace '[^a-z0-9-]', '_')
 $outcomes = [ordered]@{}
 for ($i = 0; $i -lt $requests.Count; $i++) {
  $reply = $result.replies[$i]; $label = $labels[$i]
  if ($reply.ok) {
   if ($label -like 'execute-*') {
    foreach ($property in $reply.data.PSObject.Properties) {
     if (-not $outputs.ContainsKey($property.Name)) { continue }
     $value = $property.Value
     if ($value.state -eq 'data') {
      $expected = $outputs[$property.Name]
      if ($expected -and $expected -ne 'any' -and $value.packet.root.type -ne $expected) { throw "$kind $label returned $($value.packet.root.type) on $($property.Name), declared $expected" }
     } elseif ($value.state -ne 'noOutput') { throw "$kind $label returned an unknown output state on $($property.Name)" }
    }
    $outcomes[$label] = 'ok'
   } else {
    $outcomes[$label] = if ($reply.data.valid) { 'valid' } else { 'invalid' }
   }
  } else {
   if (-not $reply.error -or -not $reply.error.code) { throw "$kind $label returned an unstructured failure" }
   $outcomes[$label] = 'refused:' + $reply.error.code
  }
 }
 if ($outcomes['validate-default'] -ne 'valid') { throw "$kind rejected its own default configuration" }
 if ($outcomes['validate-unknown-field'] -eq 'valid') { throw "$kind accepted an unknown configuration field" }
 if ($outcomes['execute-invalid-config'] -eq 'ok') { throw "$kind executed with an unknown configuration field" }
 if ($outcomes['execute-unicode'] -ne 'ok') { throw "$kind failed on ordinary Unicode input: $($outcomes['execute-unicode'])" }
 $summary.Add([ordered]@{kind=$kind; cases=$requests.Count; batchMs=[math]::Round($result.ms, 1); outcomes=$outcomes})
}

# Regular expressions: a compiled-size bomb within the pattern length limit
# must be refused as configuration, not run out of memory or fuel.
$bomb = '(?:(?:(?:a{50}){50}){50})'
$regexRequests = @(
 (Request 'experimental.text-regex-replace' @{method='validate'; config=@{pattern=$bomb; replacement=''; mode='all'}})
 (Request 'experimental.text-regex-search' @{method='validate'; config=@{pattern=$bomb; limit=1}})
)
$regexReplies = (Invoke-Batch $regexRequests 'regex-size').replies
foreach ($reply in $regexReplies) {
 if ($reply.ok -and $reply.data.valid) { throw 'A regular expression above the compiled size limit was accepted' }
 if (-not $reply.ok -and -not $reply.error.code) { throw 'A regular expression size refusal was unstructured' }
}

if ($Report) {
 [IO.File]::WriteAllText($Report, (ConvertTo-Json -InputObject @($summary.ToArray()) -Depth 6), [Text.UTF8Encoding]::new($false))
}
Write-Output "Adoption candidates: $($candidates.Count) kinds, $(($summary | ForEach-Object { $_.cases } | Measure-Object -Sum).Sum) real Wasm boundary cases passed"
