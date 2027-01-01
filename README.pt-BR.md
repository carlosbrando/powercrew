# Powercrew

*[English](README.md)*

Várias IAs de programação, Unity, Blender e Xcode em um Mac só, sem estourar a memória.

As IAs são leves. O que elas abrem não é: uma bateria de testes do Unity usa 8 GB, um render do Blender usa 6 GB, e duas
IAs pedindo as duas coisas ao mesmo tempo travam o computador. O Powercrew fica no meio. Ele começa o que cabe, põe o
resto na fila, diz por que algo espera, e freia antes que o macOS precise frear.

> **Estado: fase 1 de 8.** Este é o regulador. Ele funciona ao lado do que você já usa para rodar as suas IAs. Conversa
> pelo celular, várias contas, escolha de testes e a madrugada vêm nas próximas fases.

## O que ele faz

- **Só começa o que cabe.** Soma o que você usa, o que está rodando e o que o próximo trabalho pode precisar. Esse
  último número ele aprende observando.
- **Sabe o que não dá para dividir.** Um projeto do Unity, um iPhone, uma placa de vídeo, três editores por licença. O
  Editor que você abriu também conta.
- **Freia a tempo.** Com pouca memória, para de começar trabalho; depois pausa o menos urgente; e só numa emergência
  encerra um e devolve para a fila.
- **Nunca mexe no que não abriu.** A sua janela do Unity, o navegador e as suas IAs são contados e ficam em paz.
- **Sempre diz o motivo.** `powercrew why` responde em uma linha. O que nunca vai caber é recusado na hora.
- **Não atrapalha.** Código de saída, texto e Ctrl-C passam direto. Se o serviço parar, o que está rodando continua. Se
  o Powercrew quebrar, os comandos rodam do mesmo jeito.

## Instalar

macOS 15 ou mais novo, com chip da Apple. Sem `sudo`:

```sh
curl -fsSL https://raw.githubusercontent.com/carlosbrando/powercrew/main/install.sh | sh
```

Tudo fica em `~/.powercrew`. No começo ele **só observa**: não segura nada e anota o que teria segurado.

```sh
~/.powercrew/bin/powercrew doctor             # o que este computador aguenta, e o que falta
~/.powercrew/bin/powercrew selftest           # testa tudo com processos minúsculos que fingem ser grandes
~/.powercrew/bin/powercrew watch --summary    # o que aconteceu nas últimas 24 horas
```

Use este caminho completo até rodar o `connect shell`, mais abaixo, e abrir uma janela nova. Daí em diante, `powercrew`
basta.

## Ligar

Um passo de cada vez. Todos têm volta.

| Passo | Comando | Volta |
|---|---|---|
| Trabalho pesado espera a vez | `powercrew mode queue` | `powercrew mode observe` |
| Ele também pode pausar e encerrar o que é dele | `powercrew mode full` | `powercrew mode queue` |
| Unity, Blender, Xcode, .NET, Cargo e Swift pedem a vez sozinhos | `powercrew connect shell` | `powercrew disconnect shell` |
| Os comandos pesados do Claude Code esperam em segundo plano | `powercrew connect claude` | `powercrew disconnect claude` |
| `claude` e `codex` não abrem com pouca memória | `powercrew connect agents` | `powercrew disconnect agents` |

`connect shell` vale para zsh, bash e fish, e lá o próprio `powercrew` também passa a ser encontrado. `connect claude` liga
ele junto, porque é ali que os comandos esperam. O texto dos seus comandos não muda, então as suas regras de permissão e os
seus apelidos continuam valendo. Depois de ligar um dos dois, feche e abra de novo os terminais e os agentes.

`powercrew off` solta tudo na hora, e `powercrew uninstall` deixa o computador como era.

## Usar

```sh
powercrew run -- unity test --project-path game     # quando couber
powercrew run --kind blender -- ./render.sh         # um comando que ele não conhece
powercrew run --detach -- dotnet test               # mostra um nome para o `powercrew wait`
powercrew ps                                        # o que roda, o que espera e por quê
```

| Código de saída | O que quer dizer |
|---|---|
| o do próprio comando | rodou |
| 75 | agora não: não rodou, ou foi encerrado para liberar memória; tente mais tarde. No `wait --for`: ainda não acabou |
| 69 | nunca vai caber neste computador |
| 130 | alguém encerrou, com Ctrl-C ou `powercrew stop`; não repita sem perguntar |

As configurações, a privacidade e o desenho estão no [README em inglês](README.md) e em [docs/design.md](docs/design.md).
O roteiro para testar no seu Mac está em [docs/aceite.md](docs/aceite.md).
