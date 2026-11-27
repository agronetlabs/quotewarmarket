# Guarda a chave da API da Anthropic numa variável de ambiente do seu usuário
# (ANTHROPIC_API_KEY), para o avaliador local (crates/qwm-eval). A digitação é
# oculta e nada vai para o repositório. Para remover depois:
#   [Environment]::SetEnvironmentVariable("ANTHROPIC_API_KEY", $null, "User")

$seguro = Read-Host "Cole a chave da API da Anthropic (sk-ant-...)" -AsSecureString
$chave = [System.Net.NetworkCredential]::new("", $seguro).Password
if (-not $chave.StartsWith("sk-ant-")) { throw "A chave deve começar com sk-ant-" }
[Environment]::SetEnvironmentVariable("ANTHROPIC_API_KEY", $chave, "User")
Remove-Variable chave
Write-Host "ANTHROPIC_API_KEY gravada na variável de usuário."
