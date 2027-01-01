# Aceite no Mac

Roteiro para o Claude Code do Mac seguir. Um passo por vez, e só segue se o anterior deu certo. No fim de cada um, conte
em uma ou duas frases o que aconteceu. Para soltar tudo a qualquer momento: `~/.powercrew/bin/powercrew off`.

**Regras**
- Não encerre nenhum programa que você não abriu.
- Não rode os passos 4 a 6 com trabalho não salvo aberto no Unity.
- Não copie para issues ou PRs nomes de projeto, caminhos ou capturas de tela.

## 1. Instalar

```sh
curl -fsSL https://raw.githubusercontent.com/carlosbrando/powercrew/main/install.sh | sh
~/.powercrew/bin/powercrew doctor
```

Use este caminho completo até o passo 4. Só depois do `connect shell`, em uma janela nova, o terminal acha o `powercrew`
pelo nome. A instalação manda uma notificação de teste: confirme com o dono se ela apareceu. Se não, siga o que a
instalação disse para permitir.

**Deu certo se:** o `doctor` não mostra nenhum `problema` e diz quantos Unity cabem.

## 2. Observar por 24 horas

Trabalhe como sempre. No dia seguinte:

```sh
~/.powercrew/bin/powercrew watch --summary
```

**Deu certo se:** as horas anotadas batem com o tempo em que o Mac ficou acordado, e os picos por tipo parecem reais.

Se o Mac engasgou mesmo sem sair do verde, aumente a folga. O `doctor` diz quanto fica "sempre de folga" hoje: some uns
4 GB e escreva o resultado no `~/.powercrew/config.toml`. Se hoje são 12,8 GB, por exemplo:

```toml
[limits]
slack = "17GB"
```

## 3. Autoteste

```sh
~/.powercrew/bin/powercrew selftest
```

**Deu certo se:** as 8 linhas dizem `ok`. Leva uns 40 segundos e não toca em nada real.

## 4. Fila

```sh
mkdir -p ~/antes && cp ~/.zshrc ~/.claude/settings.json ~/antes/    # para comparar no passo 7
~/.powercrew/bin/powercrew mode queue
~/.powercrew/bin/powercrew connect shell
~/.powercrew/bin/powercrew connect claude
```

Abra uma janela nova do Terminal. Daqui em diante, `powercrew` basta.

1. Abra dois testes em PlayMode ao mesmo tempo, em duas pastas do projeto. O segundo espera, e `powercrew why` diz por
   qual trabalho.
2. Rode a instalação completa no iPhone uma vez. Ela precisa terminar sem travar em si mesma.
3. Feche o terminal no meio de um trabalho. Ele some do `powercrew ps`.

## 5. Freio

```sh
powercrew mode full
```

Para encher a memória, use só este comando, em um terminal comum e sem o Powercrew. Ele pega 1 GB por vez, e só enquanto o
Powercrew responde que a memória está no verde ou no amarelo. Depois espera 2 minutos e devolve tudo. Ctrl-C devolve na
hora.

```sh
perl -e 'open R, "</dev/urandom"; for (1..64) {
  last if (`$ENV{HOME}/.powercrew/bin/powercrew ps`)[0] !~ /verde|amarelo|green|yellow/;
  for (1..4) { my $x; read R, $x, 1<<28; push @m, $x } sleep 1 } sleep 120'
```

1. Abra um render descartável do Blender e, antes dele, outro trabalho qualquer pelo Powercrew. Encha a memória. O render
   pausa, `powercrew why` diz por quê, e depois ele retoma. A imagem final é igual.
2. Repita com um Unity de uma **cópia** do projeto. Ele retoma e termina, ou é encerrado e roda de novo inteiro.

## 6. Um dia pesado

Ligue também `powercrew connect agents` e trabalhe um dia inteiro com várias IAs.

**Deu certo se:** `powercrew watch --summary` mostra zero minuto vermelho, e nenhum trabalho se perdeu.

## 7. Desinstalar

```sh
powercrew uninstall
```

```sh
diff ~/antes/.zshrc ~/.zshrc && diff ~/antes/settings.json ~/.claude/settings.json && echo igual
ls ~/.powercrew; launchctl list | grep powercrew
```

**Deu certo se:** aparece `igual`, a pasta não existe mais e o `launchctl` não mostra nada. Depois instale de novo.
