# Configura os segredos do Worker quotewarmarket-agentes.
# - Gera o QWM_ADMIN_TOKEN, grava na variável de ambiente do seu usuário
#   e no Worker. O valor não aparece na tela.
# - Pede a chave da Anthropic (digitação oculta) e grava no Worker.
# Nada é salvo no repositório.

$ErrorActionPreference = "Stop"
$config = Join-Path $PSScriptRoot "..\crates\qwm-worker\wrangler.toml"

function Set-WorkerSecret([string]$Nome, [string]$Valor) {
    $Valor | bunx wrangler@4.164.0 secret put $Nome -c $config
    if ($LASTEXITCODE -ne 0) { throw "Falha ao gravar $Nome" }
}

# 1. Token de acesso aos agentes (64 caracteres hex, gerador criptográfico)
$bytes = [byte[]]::new(32)
[System.Security.Cryptography.RandomNumberGenerator]::Fill($bytes)
$token = [Convert]::ToHexString($bytes).ToLower()
[Environment]::SetEnvironmentVariable("QWM_ADMIN_TOKEN", $token, "User")
$env:QWM_ADMIN_TOKEN = $token
Set-WorkerSecret "QWM_ADMIN_TOKEN" $token
Write-Host "QWM_ADMIN_TOKEN gerado e gravado (variável de usuário + Worker)."

# 2. Chave da Anthropic
$seguro = Read-Host "Cole a chave da API da Anthropic (sk-ant-...)" -AsSecureString
$chave = [System.Net.NetworkCredential]::new("", $seguro).Password
if (-not $chave.StartsWith("sk-ant-")) { throw "A chave deve começar com sk-ant-" }
Set-WorkerSecret "ANTHROPIC_API_KEY" $chave
Remove-Variable chave
Write-Host "ANTHROPIC_API_KEY gravada no Worker."
Write-Host "Pronto. Feche e reabra o Claude para ele enxergar a nova variável QWM_ADMIN_TOKEN."
