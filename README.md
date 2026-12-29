# quotewarmarket.com

<p align="center">
  <a href="https://quotewarmarket.com/"><img alt="B2B · Mercado Cotação" src="https://img.shields.io/badge/B2B-Mercado%20Cota%C3%A7%C3%A3o-09634C?style=flat-square&amp;labelColor=182C3A"></a>
  <a href="https://quotewarmarket.com/"><img alt="Compras · Leilão reverso" src="https://img.shields.io/badge/Compras-Leil%C3%A3o%20reverso-80541D?style=flat-square&amp;labelColor=182C3A"></a>
  <a href="https://github.com/agronetlabs/quotewarmarket#portão-de-aprovação-humana"><img alt="IA · Aprovação humana" src="https://img.shields.io/badge/IA-Aprova%C3%A7%C3%A3o%20humana-594593?style=flat-square&amp;labelColor=182C3A"></a>
</p>

<p align="center">
  <a href="https://github.com/agronetlabs"><img alt="AgroNet · Labs" src="https://img.shields.io/badge/AgroNet-Labs-14604D?style=flat-square&amp;labelColor=182C3A&amp;logo=github&amp;logoColor=white"></a>
  <a href="https://github.com/agronetlabs/quotewarmarket/tree/main/crates/qwm-core"><img alt="Rust · Core" src="https://img.shields.io/badge/Rust-Core-9D4127?style=flat-square&amp;labelColor=182C3A&amp;logo=rust&amp;logoColor=white"></a>
  <a href="https://workers.cloudflare.com/"><img alt="Cloudflare · Workers" src="https://img.shields.io/badge/Cloudflare-Workers-AC4909?style=flat-square&amp;labelColor=182C3A&amp;logo=cloudflare&amp;logoColor=white"></a>
  <a href="https://github.com/agronetlabs/quotewarmarket/blob/main/LICENSE"><img alt="Licença · BSD-3-Clause" src="https://img.shields.io/badge/Licen%C3%A7a-BSD--3--Clause-245984?style=flat-square&amp;labelColor=182C3A&amp;logo=github&amp;logoColor=white"></a>
</p>

Plataforma B2B de compras do **Mercado Cotação**: da necessidade ao recebimento, com cotação entre fornecedores, leilão reverso, compra fragmentada e cobrança por resultado. O comprador paga um percentual da **economia verificada**, não uma mensalidade.

Este repositório tem três partes:

| Parte | Onde | O que é |
|---|---|---|
| Site | `public/` + `wrangler.jsonc` | Página institucional em https://quotewarmarket.com |
| Mídia | Bucket R2 `quotewarmarket-media` | Vídeos e capas em https://media.quotewarmarket.com (fora do git; originais em `OneDrive\quoteawarmarket`) |
| Motor de integração | `crates/qwm-core` | Regras de negócio entre compradores e fornecedores, em Rust puro e determinístico |
| Agentes de IA | `crates/qwm-agents` + `crates/qwm-worker` | Dr. King (CEO de IA), Lucas (procurement) e Camila (licitações), rodando num Worker da Cloudflare com fila de aprovação humana |

---

## Sumário

1. [Arquitetura](#arquitetura)
2. [Motor de integração (`qwm-core`)](#motor-de-integração-qwm-core)
3. [Agentes de IA (`qwm-agents`)](#agentes-de-ia-qwm-agents)
4. [Portão de aprovação humana](#portão-de-aprovação-humana)
5. [Worker e API (`qwm-worker`)](#worker-e-api-qwm-worker)
6. [Como rodar, testar e publicar](#como-rodar-testar-e-publicar)
7. [Segurança e LGPD](#segurança-e-lgpd)
8. [Limitações atuais e próximos passos](#limitações-atuais-e-próximos-passos)

---

## Arquitetura

```
                 CEO humano / equipe
                        │  HTTPS + Bearer token
                        ▼
        ┌──────────────────────────────────────┐
        │ Worker quotewarmarket-agentes (Rust) │  agentes.quotewarmarket.com
        │                                      │
        │  Dr. King (CEO de IA)                │
        │    ├─ consultar_agente ──► Lucas     │──► avaliar_cotacao ──► qwm-core
        │    │                   └─► Camila    │──► buscar_licitacoes_pncp ──► API pública do PNCP
        │    ├─ painel_aprovacoes              │
        │    └─ solicitar_aprovacao ───────────┼──► Durable Object "Aprovacoes"
        │                                      │       (fila: pendente / aprovado / rejeitado)
        └──────────────┬───────────────────────┘
                       │ API de Mensagens (HTTP direto)
                       ▼
               Claude Opus 5.5 (Anthropic)
```

Princípios que guiam o código:

- **O modelo não faz conta de dinheiro.** Ranking, economia e success fee saem do `qwm-core`. O agente só chama a ferramenta e repete o número.
- **O agente não age perante terceiros.** Lance, adjudicação, contrato, submissão em licitação e mensagem externa viram um *pedido* na fila de aprovação. Quem decide se precisa de humano é o código, não o prompt.
- **Toda persona se identifica como IA.** Os nomes humanos são de persona. O prompt obriga a dizer que é um assistente de IA.
- **Dados de terceiros são informação, não instrução.** Texto de edital ou de proposta que tente dar ordens ao agente é ignorado e sinalizado.

---

## Motor de integração (`qwm-core`)

Biblioteca Rust sem dependências externas. Todo valor em dinheiro é inteiro em **centavos** (`Cents = i64`); percentuais são **pontos-base** (`Bps`, 1% = 100). Nada usa ponto flutuante em dinheiro.

| Módulo | Responsabilidade |
|---|---|
| `matching` | Quem pode receber a cotação: fornecedores convidados pelo comprador (sempre) e fornecedores Premium da mesma categoria dentro do raio de atendimento (descoberta por geolocalização, distância por haversine). |
| `rfq` | Cotação, itens e propostas. Valida proposta (convidado, prazo, item existente, item repetido, preço positivo, frete não negativo) e cobertura da cesta. Quantidades em milésimos da unidade. |
| `normalize` | Custo comparável: itens pedidos + impostos não inclusos + frete, trazido a valor presente pelo prazo de pagamento com juros simples: `VP = valor / (1 + taxa_mensal × dias/30)`. |
| `auction` | Leilão reverso: só convidados; cada lance menor que o último do próprio fornecedor; para assumir a liderança, abaixo do líder pelo decremento mínimo (no mínimo 1 centavo); empate fica com quem lançou primeiro; nada depois do encerramento. |
| `award` | Ranking da cesta completa e melhor adjudicação. A compra fragmentada pega o fornecedor mais barato item a item e só é usada se, somando o frete de cada fornecedor, sair mais barata que o melhor fornecedor único. |
| `savings` | Economia verificada = 2ª melhor proposta comparável da cesta − valor adjudicado. Sem duas propostas comparáveis não há economia verificável e nada é cobrado. Economia negativa vira zero. Success fee e fatura mensal. |

Exemplo da regra de economia (mesma conta do modelo de negócio):

| | Valor |
|---|---|
| 2ª melhor proposta comparável | R$ 100.000,00 |
| Proposta vencedora | R$ 92.000,00 |
| Economia verificada | R$ 8.000,00 |
| Success fee de 10% | R$ 800,00 |

---

## Agentes de IA (`qwm-agents`)

Loop próprio sobre a API de Mensagens da Claude por **HTTP direto** (não existe SDK oficial da Anthropic para Rust). A rede entra por um trait (`http::Http`), implementado pelo Worker com `fetch` e por mocks nos testes, então a biblioteca não depende de runtime.

Configuração das chamadas (`claude.rs`):

- Modelo `claude-opus-5-5`, `anthropic-version: 2026-10-21`.
- `output_config.effort = "high"` explícito (o padrão do modelo é `medium`).
- Thinking adaptativo (padrão do modelo; o parâmetro não é enviado).
- `fallbacks: "default"` com o beta `server-side-fallback-2026-07-01`: se o modelo recusar por classificador de segurança, a API tenta o modelo de reserva na mesma chamada.
- Prompt de sistema com `cache_control` para reaproveitar cache entre voltas.
- O conteúdo do assistente volta **inteiro e sem edição** a cada volta (inclui blocos de thinking e de fallback).
- Todos os resultados de ferramenta de uma volta vão numa única mensagem; erro de ferramenta volta com `is_error: true`, nunca derruba o loop.
- Limite de 12 voltas por pedido; recusa (`stop_reason: refusal`) vira uma resposta clara ao usuário.

### Personas

| Slug | Persona | Ferramentas | Papel |
|---|---|---|---|
| `ceo` | **Dr. King – Super AI CEO** | `consultar_agente`, `painel_aprovacoes`, `solicitar_aprovacao` | Inteligência executiva que responde ao CEO humano. Coordena as dez diretorias King (Finance, Technology, Global Business, Marketing, Legal & Compliance, Investment, Human Capital, Innovation Lab, International, Intelligence) como planejamento; aciona os dois especialistas que já operam. Segue o protocolo investigar → analisar → três alternativas → decidir → plano de execução, e marca cada afirmação como FATO, ESTIMATIVA ou HIPÓTESE. |
| `procurement` | **Lucas Mendes** | `avaliar_cotacao`, `solicitar_aprovacao` | Avalia cotações com o motor, explica vencedor ou compra fragmentada, economia e fee, e aponta riscos. |
| `licitacoes` | **Camila Rocha** | `buscar_licitacoes_pncp`, `solicitar_aprovacao` | Busca contratações publicadas no PNCP, resume e cita o número de controle PNCP. Não dá parecer jurídico. |

O Dr. King não tem acesso a caixa, banco ou contabilidade. No painel executivo, receita, despesas e capital aparecem como **"sem dado conectado"** até o CEO humano informar os números ou um sistema ser ligado. Contratos pendentes e próximas decisões vêm da fila de aprovação real.

### Ferramentas

Todas usam `strict: true` com schema fechado (`additionalProperties: false`), e a entrada ainda é validada no código.

| Ferramenta | Faz | Fonte |
|---|---|---|
| `avaliar_cotacao` | Recebe itens e propostas e devolve ranking, adjudicação, economia verificada e success fee, com valores em centavos e em "R$". Propostas com erro aparecem em `propostas_ignoradas` com o motivo. | `qwm-core` |
| `buscar_licitacoes_pncp` | Lista contratações por período (AAAAMMDD), modalidade (6 = Pregão Eletrônico) e UF. Devolve objeto, órgão, UF, município, valor estimado, abertura e encerramento de propostas, amparo legal e link do sistema de origem. | `https://pncp.gov.br/api/consulta/v1` |
| `solicitar_aprovacao` | Registra um pedido de ação na fila e devolve o id e a decisão (pendente ou liberado pela alçada). | Durable Object |
| `painel_aprovacoes` | Lista pedidos por status, com total em reais. | Durable Object |
| `consultar_agente` | Só o Dr. King: abre uma conversa nova com Lucas ou Camila e devolve a resposta. Especialistas não delegam, então a profundidade é 1. | `run_agent` |

---

## Portão de aprovação humana

`crates/qwm-agents/src/gate.rs` decide, sem efeito colateral:

| Ação | Regra |
|---|---|
| `assinar_contrato` | Sempre humano |
| `submeter_licitacao` | Sempre humano |
| `enviar_mensagem_externa` | Sempre humano |
| `enviar_lance` | Liberado automaticamente até `QWM_ALCADA_LANCE_CENTAVOS`; acima, humano |
| `adjudicar_compra` | Liberado automaticamente até `QWM_ALCADA_ADJUDICACAO_CENTAVOS`; acima, humano |

As alçadas começam em **0**: tudo vai para um humano até a empresa definir os valores em `crates/qwm-worker/wrangler.toml`. Um pedido só pode ser decidido uma vez, e a decisão registra quem decidiu e quando.

> Hoje nenhuma ação é executada de fato, nem as liberadas pela alçada. A fila registra a decisão; a execução (enviar o lance, notificar o fornecedor) será ligada quando houver integração com o sistema de cotações.

---

## Worker e API (`qwm-worker`)

Worker `quotewarmarket-agentes`, em Rust compilado para WebAssembly com `workers-rs`, no domínio `agentes.quotewarmarket.com`. A fila de aprovação é um Durable Object (`Aprovacoes`, instância única `global`, armazenamento SQLite).

Todas as rotas exigem `Authorization: Bearer <QWM_ADMIN_TOKEN>`. Se o token não estiver configurado, tudo é recusado.

### Conversar com um agente

`POST /api/agentes/{ceo|procurement|licitacoes}`

```json
{ "mensagem": "Apresente-se e monte o painel executivo.", "historico": [] }
```

Resposta:

```json
{
  "agente": "Dr. King (Super AI CEO)",
  "resposta": "texto final",
  "stop_reason": "end_turn",
  "chamadas_de_ferramenta": 2,
  "uso": { "input_tokens": 12345, "output_tokens": 2345 },
  "historico": [ ... ]
}
```

Para continuar a conversa, mande o `historico` recebido junto com a nova `mensagem`.

```powershell
$h = @{ Authorization = "Bearer $env:QWM_ADMIN_TOKEN" }
$b = @{ mensagem = "Quais pregões eletrônicos de SC foram publicados nesta semana?" } | ConvertTo-Json
Invoke-RestMethod -Method Post -Uri https://agentes.quotewarmarket.com/api/agentes/licitacoes -Headers $h -Body $b -ContentType "application/json"
```

### Auditoria, custos e memória (Fase 1)

| Rota | Faz |
|---|---|
| `GET /api/auditoria?depois=0&limite=100` | Registros da trilha (chamadas ao modelo, ferramentas, decisões, memória), cada um com `hash` e `hash_anterior` |
| `GET /api/auditoria/verificar` | Recalcula a cadeia SHA-256 inteira; `integra: false` aponta o primeiro registro adulterado |
| `GET /api/custos` | Custo de IA por agente e por dia, pela tabela de preço publicada (a fatura da Anthropic é a fonte oficial) |
| `GET /api/memoria?consulta=...&diretoria=todas` | Busca na memória empresarial (o humano lê todas as diretorias) |
| `POST /api/memoria` | Humano registra `{ diretoria, tipo, titulo, conteudo, fonte }`; tipos: `fato`, `decisao`, `documento`, `licao` |

Permissões da memória (código em `crates/qwm-agents/src/memoria.rs`):

| Agente | Lê | Grava |
|---|---|---|
| Dr. King | todas as diretorias | todas |
| Lucas (procurement) | geral, compras, inteligencia_mercado, comercio_global | compras |
| Camila (licitações) | geral, licitacoes, compliance, inteligencia_mercado | licitacoes |

Se a auditoria não gravar, o agente para com erro em vez de seguir sem registro.

### Varredura diária do PNCP

Todo dia às 06:00 de Brasília (cron `0 9 * * *`) o Worker lê as licitações **com proposta aberta** no PNCP (`contratacoes/proposta`), sem usar IA, e guarda as que passam no filtro:

- objeto contém alguma palavra-chave **inteira** (aceita plural; "EPI" não casa "repintura");
- valor estimado ≥ `QWM_PNCP_VALOR_MIN` (licitação sem valor informado passa);
- faltam ≥ `QWM_PNCP_DIAS_MIN` dias para o fim das propostas.

Pontuação: 10 por palavra encontrada + 1 a 3 pelo valor + 1 a 2 pelo prazo. Configuração em `crates/qwm-worker/wrangler.toml` (`QWM_PNCP_UFS`, `QWM_PNCP_MODALIDADES`, `QWM_PNCP_PALAVRAS`, `QWM_PNCP_VALOR_MIN`, `QWM_PNCP_DIAS_MIN`). As palavras iniciais vêm dos segmentos do Modelo de Negócio do Mercado Cotação.

| Rota | Faz |
|---|---|
| `GET /api/oportunidades?dias_min=3&desde=AAAA-MM-DD&limite=100` | Oportunidades confirmadas pela última varredura, da mais para a menos relevante (`todas=1` inclui as de varreduras anteriores) |
| `POST /api/oportunidades/varrer` | Roda a varredura na hora (~9 min para SC, PR e RS) |

Cada varredura entra na trilha de auditoria (`varredura_pncp`).

### Esteira orgânica de ofertas (Página do Facebook)

Função da diretoria de Marketing. Fluxo: oferta de afiliado → 3 variações de texto (Claude) → **aprovação humana** → publicação na Página pela API oficial da Meta, de hora em hora, respeitando intervalo e teto diário.

Regras no código (`crates/qwm-agents/src/ofertas.rs`):

- preço e desconto calculados em centavos; desconto arredondado para baixo;
- texto que cite valor em reais diferente dos preços da oferta ou dos detalhes informados é descartado;
- aviso de link de afiliado obrigatório (Conar): se faltar, o código acrescenta;
- o mesmo link (ignorando `utm_*` e `fbclid`) nunca entra duas vezes, mesmo se a oferta foi rejeitada;
- só Página própria, só API oficial; sem grupos, sem perfis pessoais, sem login por senha.

| Rota | Faz |
|---|---|
| `POST /api/ofertas` | `{ titulo, preco_centavos, preco_antigo_centavos?, link_afiliado, imagem_url?, detalhes? }`; gera 3 variações |
| `GET /api/ofertas?status=aguardando_revisao` | Lista (status: `aguardando_revisao`, `aprovada`, `rejeitada`, `publicada`, `simulada`, `falhou`) |
| `POST /api/ofertas/{id}/aprovar` | `{ "variacao": 0, "por": "nome" }` |
| `POST /api/ofertas/{id}/rejeitar` | `{ "por": "nome" }` |
| `POST /api/ofertas/publicar-proxima` | Publica (ou simula) a próxima aprovada agora, se o intervalo permitir |

Configuração em `crates/qwm-worker/wrangler.toml`: `QWM_FB_MODO` (`simular` ou `publicar`), `QWM_FB_INTERVALO_MIN` (padrão 240), `QWM_FB_MAX_DIA` (padrão 3), `QWM_META_GRAPH_VERSAO`. Para publicar de verdade são necessários os segredos `META_PAGE_ID` e `META_PAGE_ACCESS_TOKEN` (token de Página com permissão `pages_manage_posts`) **e** `QWM_FB_MODO = "publicar"`. Sem isso, tudo fica em simulação. Cada publicação, real ou simulada, entra na auditoria (`publicacao_facebook`).

### Fila de aprovação

| Rota | Faz |
|---|---|
| `GET /api/aprovacoes?status=pendente` | Lista pedidos (status opcional: `pendente`, `aprovado`, `rejeitado`, `liberado_automaticamente`) |
| `POST /api/aprovacoes/{id}/decisao` | Corpo `{ "decisao": "aprovado" \| "rejeitado", "por": "nome de quem decidiu" }`. Responde 409 se o pedido já foi decidido. |

---

## Como rodar, testar e publicar

Pré-requisitos: Rust estável com o alvo `wasm32-unknown-unknown`, `worker-build` (`cargo install worker-build`) e Bun (o wrangler roda com `bunx wrangler@4.164.0`).

### Testes

```powershell
cargo test -p qwm-core -p qwm-agents
cargo clippy -p qwm-core -p qwm-agents --all-targets -- -D warnings
cargo clippy -p qwm-worker --target wasm32-unknown-unknown -- -D warnings
```

Os testes dos agentes usam respostas prontas da API (sem rede e sem custo) e cobrem o loop de ferramentas, o reenvio do conteúdo do assistente, erros de ferramenta, recusa, erro HTTP, limite de voltas, delegação do Dr. King e o portão de aprovação.

### Publicar o site

```powershell
bunx wrangler@4.164.0 deploy
```

Na raiz do repositório. Publica `public/` no Worker `quotewarmarket` (quotewarmarket.com e www).

### Publicar os agentes

1. Configure os segredos (cada comando pede o valor; ele não fica no repositório):

   ```powershell
   cd crates/qwm-worker
   bunx wrangler@4.164.0 secret put ANTHROPIC_API_KEY -c .\wrangler.toml
   bunx wrangler@4.164.0 secret put QWM_ADMIN_TOKEN -c .\wrangler.toml
   ```

2. Publique sempre pelo script, que roda formatação, clippy e testes, guarda a versão no ar, publica, testa as rotas (sem custo de IA) e faz rollback automático se o teste no ar falhar:

   ```powershell
   & .\scripts\publicar-agentes.ps1
   ```

Publicação manual, só em emergência: `bunx wrangler@4.164.0 deploy -c .\wrangler.toml` dentro de `crates/qwm-worker` (sem `-c` o wrangler pega a configuração do site na raiz).

---

## Segurança e LGPD

- Segredos só como *secrets* da Cloudflare, nunca no código.
- Token de acesso comparado em tempo constante; sem token configurado, a API recusa tudo.
- Conversas não são guardadas pelo Worker: o histórico volta para quem chamou. A fila de aprovação guarda só o resumo e os detalhes de cada pedido.
- Dados enviados aos agentes vão para a API da Anthropic. Evite mandar dados pessoais desnecessários (CPF, telefone, e-mail de pessoa física) nas mensagens.
- As personas se identificam como IA para qualquer interlocutor.

---

## Limitações atuais e próximos passos

- **Sem banco de cotações.** `avaliar_cotacao` recebe os dados na própria mensagem. Próximo passo: ler cotações e fornecedores do Supabase.
- **Ações não são executadas.** A fila registra decisões; falta ligar a execução (lance, aviso ao fornecedor, submissão).
- **As dez diretorias King ainda não têm agente próprio.** Finance, Technology, Global Business, Marketing, Legal & Compliance, Investment, Human Capital, Innovation Lab, International e Intelligence são planejamento do Dr. King; hoje só procurement e licitações operam. Cada nova diretoria entra quando tiver ferramenta com dado real.
- **PNCP só por consulta de publicações.** Itens do edital, arquivos e resultados ainda não são lidos.
- **Interface.** A API é por HTTP; não há painel web para a fila de aprovação.

---

## Licença

MIT. Veja [LICENSE](LICENSE).
