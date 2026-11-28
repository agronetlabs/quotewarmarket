# Grava no Worker quotewarmarket-agentes os segredos da Página do Facebook:
#   META_PAGE_ID            número da Página (Configurações da Página > Sobre, ou Meta Business Suite)
#   META_PAGE_ACCESS_TOKEN  token de acesso da PÁGINA (não do usuário), com a permissão pages_manage_posts
# A digitação do token é oculta e nada vai para o repositório.
# Isto NÃO liga a publicação real: o modo continua "simular" até QWM_FB_MODO = "publicar".

$ErrorActionPreference = "Stop"
$config = Join-Path $PSScriptRoot "..\crates\qwm-worker\wrangler.toml"

function Set-WorkerSecret([string]$Nome, [string]$Valor) {
    $Valor | bunx wrangler@4.164.0 secret put $Nome -c $config
    if ($LASTEXITCODE -ne 0) { throw "Falha ao gravar $Nome" }
}

$pagina = (Read-Host "ID da Página do Facebook (só números)").Trim()
if ($pagina -notmatch '^\d{5,25}$') { throw "O ID da Página deve conter só números." }

$seguro = Read-Host "Token de acesso da Página" -AsSecureString
$token = [System.Net.NetworkCredential]::new("", $seguro).Password.Trim()
if ($token.Length -lt 50) { throw "Token curto demais; confira se copiou o token da Página inteiro." }

# Confere na própria Meta, sem mostrar o token, se ele é da Página informada.
$r = Invoke-RestMethod "https://graph.facebook.com/v23.0/me?fields=id,name" -Headers @{ Authorization = "Bearer $token" }
if ($r.id -ne $pagina) { throw "O token é de '$($r.name)' (id $($r.id)), não da Página $pagina. Use o token da Página." }
Write-Host "Token confere: Página '$($r.name)'."

Set-WorkerSecret "META_PAGE_ID" $pagina
Set-WorkerSecret "META_PAGE_ACCESS_TOKEN" $token
Remove-Variable token
Write-Host "Segredos da Meta gravados. A publicação real só começa quando o modo for trocado para 'publicar'."
