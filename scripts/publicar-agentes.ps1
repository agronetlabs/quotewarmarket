# Publica o Worker quotewarmarket-agentes com proteção:
# 1. formatação, clippy (nativo e wasm) e testes; qualquer falha interrompe;
# 2. guarda a versão que está no ar;
# 3. publica;
# 4. testa as rotas no ar (sem chamar a IA, custo zero);
# 5. se o teste falhar, volta para a versão anterior (rollback).
# Uso: & .\scripts\publicar-agentes.ps1

$ErrorActionPreference = "Stop"
$raiz = Resolve-Path (Join-Path $PSScriptRoot "..")
$config = Join-Path $raiz "crates\qwm-worker\wrangler.toml"
$base = "https://agentes.quotewarmarket.com"

function Invoke-Etapa([string]$Nome, [scriptblock]$Bloco) {
    Write-Host "==> $Nome"
    & $Bloco
    if ($LASTEXITCODE -ne 0) { throw "Falhou: $Nome" }
}

Push-Location $raiz
try {
    Invoke-Etapa "Formatação" { cargo fmt --check }
    Invoke-Etapa "Clippy nativo" { cargo clippy -p qwm-core -p qwm-agents --all-targets -q -- -D warnings }
    Invoke-Etapa "Clippy wasm" { cargo clippy -p qwm-worker --target wasm32-unknown-unknown -q -- -D warnings }
    Invoke-Etapa "Testes" { cargo test -q -p qwm-core -p qwm-agents }

    $anterior = (bunx wrangler@4.164.0 deployments status -c $config --json | Out-String | ConvertFrom-Json).versions[0].version_id
    Write-Host "Versão no ar antes da publicação: $anterior"

    Push-Location (Join-Path $raiz "crates\qwm-worker")
    try { Invoke-Etapa "Publicação" { bunx wrangler@4.164.0 deploy -c $config } } finally { Pop-Location }

    $token = [Environment]::GetEnvironmentVariable("QWM_ADMIN_TOKEN", "User")
    if (-not $token) { throw "Variável QWM_ADMIN_TOKEN não encontrada; não dá para testar no ar." }
    $h = @{ Authorization = "Bearer $token" }
    $falhas = @()
    try { Invoke-WebRequest "$base/api/aprovacoes" -UseBasicParsing | Out-Null; $falhas += "rota aceitou pedido sem token" }
    catch { if ([int]$_.Exception.Response.StatusCode -ne 401) { $falhas += "sem token deveria dar 401" } }
    foreach ($rota in "/api/aprovacoes", "/api/custos", "/api/memoria?consulta=teste") {
        try { Invoke-RestMethod "$base$rota" -Headers $h | Out-Null } catch { $falhas += "$rota falhou: $($_.Exception.Message)" }
    }
    try { $v = Invoke-RestMethod "$base/api/auditoria/verificar" -Headers $h; if (-not $v.integra) { $falhas += "auditoria não íntegra" } }
    catch { $falhas += "/api/auditoria/verificar falhou: $($_.Exception.Message)" }

    if ($falhas.Count -gt 0) {
        Write-Host "Teste no ar falhou:`n - $($falhas -join "`n - ")" -ForegroundColor Red
        Write-Host "Voltando para $anterior ..."
        bunx wrangler@4.164.0 rollback $anterior -c $config -y -m "Rollback automático: teste no ar falhou"
        throw "Publicação desfeita."
    }
    Write-Host "Publicado e testado no ar." -ForegroundColor Green
}
finally { Pop-Location }
