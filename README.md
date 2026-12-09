<p align="center">
  <img src="assets/logo.png" alt="JL2 Solutions" width="420">
</p>

<h3 align="center">Ficha Técnica · Diagnóstico do PC</h3>
<p align="center">Tecnologia. Suporte. Confiança.</p>

---

Programa para Windows que, ao ser aberto, analisa o computador e monta uma **ficha técnica completa**. Ele também verifica a **saúde dos discos** e faz um **teste de desempenho** que acompanha a temperatura do processador. É um único arquivo `.exe`, sem instalação: dá para levar num pendrive e usar em qualquer PC com Windows 10 ou 11.

## Funcionalidades

### Ficha técnica
- **Sistema:** nome do computador, fabricante e modelo.
- **Windows:** edição, versão, build, arquitetura, ativação, data de instalação e último boot.
- **Processador:** modelo, núcleos, threads e frequência.
- **Memória RAM:** total instalado, tipo, velocidade, **capacidade máxima suportada** pela placa-mãe e pentes por slot.
- **Placa-mãe e BIOS:** fabricante, modelo e versão.
- **Discos:** SSD, HD ou NVMe, com capacidade e partições.
- **Placa de vídeo e rede.**
- **Salvar PDF:** gera uma ficha formatada e pergunta onde salvar (janela "Salvar como" do Windows).
- **Copiar:** copia a ficha como texto.

### Saúde do disco
- Setores defeituosos, realocados e pendentes, além de erros de leitura e escrita (SMART).
- Desgaste e vida útil do SSD, temperatura e horas ligado.
- Verificação do sistema de arquivos de cada unidade.
- Cada disco recebe um veredito: **Boa**, **Atenção** ou **Ruim**.

### Desempenho
- Teste de estresse do processador de 1, 3 ou 10 minutos, com uma pontuação para 1 núcleo e outra para todos os núcleos.
- Gráfico da temperatura e do uso ao longo do teste, com a **temperatura máxima** atingida e a queda de desempenho por calor.
- Parada automática se a temperatura chegar a 100 °C.

### Otimização (Windows 10 e 11)
- Ajustes seguros, separados por categoria e marcados um a um:
  - **Limpeza:** arquivos temporários, cache do Windows Update e Prefetch.
  - **Inicialização e serviços:** apps não essenciais ao ligar o PC, telemetria e serviços pouco usados.
  - **Energia e visual:** planos Alto desempenho e Desempenho máximo, e efeitos visuais.
  - **Rede e sistema:** limpeza do cache de DNS e menus mais rápidos.
- Botões **Recomendadas** e **Selecionar tudo**.
- Cria um **ponto de restauração** antes de aplicar, para dar para desfazer tudo.
- Mostra o progresso e um registro do que foi feito em cada passo.

### Pendrive bootável
- **Windows 10/11:** abre a página oficial da Microsoft para baixar a ISO e depois grava a ISO escolhida.
- **Ubuntu, Linux Mint e Debian:** baixa a versão mais recente do site oficial, com barra de progresso, botão de cancelar e conferência do SHA-256.
- Lista apenas pendrives USB; o disco do Windows nunca aparece.
- Antes de apagar, pede uma **confirmação explícita**.
- Etapas visíveis: Baixar ISO → Formatar pendrive → Gravar arquivos → Concluído.
- Grava em **UEFI + Legacy (MBR)** ou **só UEFI (GPT)**.

### Backup antes de formatar
- Encontra sozinho Área de Trabalho, Documentos, Downloads, Imagens, Vídeos e Músicas (mesmo se estiverem no OneDrive ou em outro disco) e permite **adicionar outras pastas**.
- Mostra o tamanho e a quantidade de arquivos antes de começar.
- **Disco ou pendrive:** cópia direta em pasta ou um único **.zip**; confere o espaço livre e avisa se o destino estiver no disco do Windows.
- **Nuvem:** OneDrive, Google Drive ou S3 (AWS, Backblaze, Wasabi, R2) através do **rclone** oficial, baixado e conferido pelo SHA-256. O login é feito no navegador; nenhuma senha fica no programa. Tenta de novo sozinho se a internet cair.
- **Google Drive com app próprio:** se o Google responder `403 rate_limit_exceeded`, use um Client ID/secret seu em **Avançado · credenciais OAuth próprias**, nas variáveis `GOOGLE_DRIVE_CLIENT_ID` / `GOOGLE_DRIVE_CLIENT_SECRET` ou num `.env` ao lado do programa (veja `.env.example`). O `.env` não vai para o GitHub.
- Progresso com arquivo atual, %, velocidade, tempo decorrido e tempo restante, e botão **Cancelar**.
- Arquivos em uso ou sem permissão são pulados e listados no **relatório final**, que também é salvo junto com o backup.

### Visual
- Design system JL2 Solutions: tema escuro e claro, fonte Space Grotesk e ícones coolicons.

## Como gerar o programa (Windows)

1. Baixe este repositório: botão **Code → Download ZIP**, depois extraia a pasta.
2. Dê dois cliques em **`COMPILAR-NO-WINDOWS.bat`**. Se o compilador Rust não estiver instalado, o script instala sozinho; a primeira vez leva alguns minutos.
3. Ao terminar, o arquivo **`Ficha Tecnica.exe`** aparece na pasta.

Quem já tem o Rust instalado pode compilar direto:

```bash
cargo build --release
```

## Uso

- Ao abrir, o Windows pede **permissão de administrador**. Ela é necessária para ler os contadores dos discos e os sensores de temperatura.
- Se o teste de desempenho não mostrar a temperatura, clique em **"Instalar leitor de temperatura"**. Isso instala o LibreHardwareMonitor (gratuito) e precisa de internet uma única vez.
- A análise de saúde do disco pode levar alguns minutos, porque verifica o sistema de arquivos de cada unidade.

## Estrutura

| Pasta / arquivo | Conteúdo |
|---|---|
| `src/main.rs` | Janela principal, ficha técnica e PDF |
| `src/saude.rs`, `src/saude.ps1` | Saúde do disco |
| `src/backup.rs` | Backup antes de formatar (local e nuvem) |
| `src/teste.rs`, `src/temperatura.ps1` | Teste de desempenho e leitura de temperatura |
| `src/coletar.ps1` | Coleta das informações no Windows |
| `src/otimizar.rs` | Otimização do Windows |
| `src/usb.rs`, `src/usb_*.ps1` | Download de ISO e pendrive bootável |
| `src/tema.rs` | Design system (cores, fontes, componentes) |
| `src/pdf.rs` | Geração do PDF |
| `assets/` | Logo, ícones e fontes |

Tecnologias: Rust, egui/eframe e PowerShell/WMI.

## Créditos

- Ícones: [coolicons](https://github.com/krystonschwarze/coolicons), de Kryston Schwarze, licença MIT (`assets/icons/LICENSE-coolicons.txt`).
- Fonte: Space Grotesk, licença SIL OFL (`assets/fonts/LICENSE-SpaceGrotesk-OFL.txt`).

---

<p align="center">JL2 Solutions · 2026</p>
