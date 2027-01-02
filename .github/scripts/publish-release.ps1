$ErrorActionPreference = 'Stop'
if ($env:RELEASE_ID -notmatch '^[0-9]+$') { throw 'Missing draft ID' }
$path = "repos/$env:GITHUB_REPOSITORY/releases/$env:RELEASE_ID"

function Get-VerifiedDraft {
  $release = gh api $path | ConvertFrom-Json
  if ($LASTEXITCODE -or !$release.draft -or $release.prerelease -or $release.tag_name -cne $env:TAG) {
    throw 'Expected the stable release draft'
  }
  if (($release.body -split '\r?\n') -cnotcontains 'macOS arm64 · unsigned') { throw 'Missing macOS release notice' }
  $ref = gh api "repos/$env:GITHUB_REPOSITORY/git/ref/tags/$env:TAG" | ConvertFrom-Json
  if ($LASTEXITCODE -or $ref.object.sha -ne $env:TAG_OBJECT) { throw 'Release tag changed' }
  return $release
}

function Test-Manifest([string]$File) {
  cargo run --manifest-path src-tauri/Cargo.toml --locked --release --example verify_update -- verify $env:INSTALLER $env:MAC_ARCHIVE $File
  if ($LASTEXITCODE) { throw 'Invalid updater manifest' }
}

# Only these six files are public. The Mac signature travels inside latest.json.
$files = @($env:INSTALLER, "$env:INSTALLER.sig", $env:CLI_PATH, $env:MAC_DMG, $env:MAC_ARCHIVE, 'latest.json')
$digests = @{}
Test-Manifest latest.json
foreach ($item in $files) {
  $file = Get-Item -LiteralPath $item
  if (!$file.Length) { throw "Empty release asset: $item" }
  $name = $file.Name.Replace(' ', '.')
  $digests[$name] = "sha256:$((Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash)"
  $draft = Get-VerifiedDraft
  $previous = $draft.assets | Where-Object name -CEQ $name
  if ($previous) {
    # tauri-action already uploads NSIS and its sidecar. Always replace its manifest last.
    if ($name -ne 'latest.json' -and $previous.digest -eq $digests[$name]) { continue }
    gh api --method DELETE "repos/$env:GITHUB_REPOSITORY/releases/assets/$($previous.id)"
    if ($LASTEXITCODE) { throw "Could not replace $name" }
    $null = Get-VerifiedDraft
  }
  $type = if ($name -eq 'latest.json') { 'application/json' } else { 'application/octet-stream' }
  gh api --method POST "https://uploads.github.com/$path/assets?name=$name" --input $file.FullName -H "Content-Type: $type" -H "Content-Length: $($file.Length)" --silent
  if ($LASTEXITCODE) { throw "Could not upload $name" }
}

$draft = Get-VerifiedDraft
if ($draft.assets.Count -ne 6 -or $digests.Count -ne 6) { throw 'Expected exactly six assets' }
foreach ($name in $digests.Keys) {
  $asset = $draft.assets | Where-Object name -CEQ $name
  if ($asset.state -ne 'uploaded' -or $asset.digest -ne $digests[$name]) { throw "Digest mismatch: $name" }
}

# The draft digest binds the exact bytes verified above to the asset on GitHub.
gh api --method PATCH $path -F draft=false -f make_latest=true --jq .html_url
if ($LASTEXITCODE) { throw 'Could not publish release' }

$endpoint = (Get-Content src-tauri/tauri.conf.json -Raw | ConvertFrom-Json).plugins.updater.endpoints[0]
$public = Join-Path $env:RUNNER_TEMP 'published-latest.json'
for ($attempt = 1; $attempt -le 12; $attempt++) {
  try {
    Invoke-WebRequest -Uri $endpoint -OutFile $public -TimeoutSec 20 -Headers @{'Cache-Control'='no-cache'}
    if ("sha256:$((Get-FileHash -LiteralPath $public -Algorithm SHA256).Hash)" -eq $digests['latest.json']) {
      Test-Manifest $public
      return
    }
  } catch {
    Write-Warning $_
  }
  Start-Sleep -Seconds 10
}
throw 'Release published, but the public updater endpoint did not serve the verified manifest'
