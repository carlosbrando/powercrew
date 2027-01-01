// The words of the page itself: its buttons and labels, in English and Portuguese. The Mac says what happens and why.
// Command names stay in English in both.

const WORDS = {
  talk: ["Talk", "Conversa"],
  requests: ["Requests", "Pedidos"],
  mac: ["Mac", "Mac"],
  request: ["Request", "Pedido"],
  project: ["Project", "Projeto"],
  back: ["Back", "Voltar"],
  close: ["Close", "Fechar"],
  now: ["now", "agora"],

  // Talk
  ask: ["What would you like to do?", "O que você quer fazer?"],
  askMore: [
    "Touch below and speak. You can ask for several things at once.",
    "Toque aqui embaixo e fale. Pode pedir várias coisas de uma vez.",
  ],
  field: ["Speak or write…", "Fale ou escreva…"],
  fieldHere: ["Talk about this request…", "Fale sobre este pedido…"],
  fieldCard: ["Or answer in your words…", "Ou responda do seu jeito…"],
  fieldOver: ["Ask for a change to this…", "Peça uma mudança nisto…"],
  picture: ["Add a picture", "Juntar uma foto"],
  noPicture: ["This picture could not be read.", "Não deu para ler esta foto."],
  remove: ["Remove", "Remover"],
  send: ["Send", "Mandar"],
  later: ["It reads this at its next pause.", "Ele lê isto na próxima pausa."],
  sendNow: ["Interrupt and send now", "Interromper e mandar já"],
  more: [
    (n) => (n === 1 ? "1 more needs you" : `${n} more need you`),
    (n) => (n === 1 ? "Mais 1 precisa de você" : `Mais ${n} precisam de você`),
  ],
  noProject: ["Almost ready", "Quase pronto"],
  noProjectMore: [
    "One project is missing. On the Mac, go to its folder and type:",
    "Falta um projeto. No Mac, vá até a pasta dele e digite:",
  ],

  // What becomes of a message
  kept: ["Kept on the phone", "Guardado no celular"],
  loose: ["Not sent yet. Leave this open", "Ainda não foi. Deixe isto aberto"],
  received: ["Received", "Recebido"],
  read: ["Read", "Lido"],
  again: ["Send again", "Mandar de novo"],
  away: ["Throw away", "Jogar fora"],
  thanks: ["Thank you. Going on.", "Obrigado. Continuando."],

  // Requests
  needs_you: ["Needs you", "Precisa de você"],
  working: ["Under way", "Andando"],
  landing: ["Going in", "Entrando"],
  waiting: ["Waiting", "Esperando"],
  done: ["Ready", "Prontos"],
  dropped: ["Given up", "Desistidos"],
  nothing: ["Nothing under way", "Nada andando"],
  nothingMore: ["Ask for something in Talk.", "Peça algo na Conversa."],
  gone: ["This request is not here any more.", "Este pedido não está mais aqui."],

  // A request
  play: ["Play", "Jogar"],
  pause: ["Stop", "Parar"],
  go: ["Go on", "Continuar"],
  drop: ["Give up", "Desistir"],
  undo: ["Undo", "Desfazer"],
  dropSure: ["Give up on this?", "Desistir disto?"],
  dropMore: ["What was done is kept for 14 days.", "O que foi feito fica guardado por 14 dias."],
  undoSure: ["Undo this?", "Desfazer isto?"],
  undoMore: [
    "It goes back to how it was, and is tested like any change. What came later stays.",
    "Volta a ser como era, e passa pelos mesmos testes. O que veio depois continua.",
  ],
  understood: ["This is what I understood", "Entendi assim"],
  said: ["What was said", "O que foi dito"],
  how: ["How it went", "Como foi"],
  details: ["Details", "Detalhes"],
  detailsBranch: ["Branch", "Branch"],
  detailsPull: ["Open the pull request", "Abrir o pull request"],
  detailsService: ["What Powercrew told the agent", "O que o Powercrew disse ao agente"],
  text: ["Read what it says", "Ler o que diz"],
  show: ["Show the picture", "Mostrar a foto"],

  // The Mac
  accounts: ["Accounts", "Contas"],
  noAccount: ["No account yet. On the Mac, type:", "Nenhuma conta ainda. No Mac, digite:"],
  short: ["Hours", "Horas"],
  long: ["Week", "Semana"],
  used: [(n) => `${n}% used`, (n) => `${n}% usado`],
  unknown: ["not known", "não se sabe"],
  devices: ["Phones and browsers", "Celulares e navegadores"],
  this: ["This one", "Este aqui"],
  seen: [
    (ago) => (ago === "now" ? "Seen now" : `Seen ${ago} ago`),
    (ago) => (ago === "agora" ? "Visto agora" : `Visto há ${ago}`),
  ],
  removeSure: [(name) => `Remove ${name}?`, (name) => `Remover ${name}?`],
  removeMore: [
    "It cannot talk to the Mac any more, until you show it a new code.",
    "Ele não fala mais com o Mac, até você mostrar um novo código.",
  ],
  notices: ["Notices", "Avisos"],
  mayI: ["May I send you notices?", "Posso avisar você?"],
  mayIMore: [
    "Only when I need you, when something is ready, and when something stopped.",
    "Só quando preciso de você, quando algo fica pronto e quando algo parou.",
  ],
  turnOn: ["Turn on notices", "Ligar avisos"],
  notNow: ["Not now", "Agora não"],
  test: ["Send a test notice", "Mandar um aviso de teste"],
  tested: [
    "It is on its way. If it does not come, look in Settings, Notifications, Powercrew.",
    "Está a caminho. Se não chegar, veja em Ajustes, Notificações, Powercrew.",
  ],
  denied: [
    "Notices are off. Turn them on in Settings, Notifications, Powercrew.",
    "Os avisos estão desligados. Ligue em Ajustes, Notificações, Powercrew.",
  ],
  noNotices: ["This browser has no notices.", "Este navegador não tem avisos."],
  failed: ["That did not work. Try again.", "Não deu certo. Tente de novo."],

  // The first time
  home: ["Put this on your home screen", "Coloque isto na tela de início"],
  homeMore: [
    "Touch Share, then Add to Home Screen. Then open it from there, so that it can send you notices.",
    "Toque em Compartilhar e em Adicionar à Tela de Início. Depois abra por lá: só assim ele pode avisar você.",
  ],
  pair: ["Connect to your Mac", "Conectar ao seu Mac"],
  pairMore: [
    "On the Mac, type the line below. Then point the camera at the code, or write the code here.",
    "No Mac, digite a linha abaixo. Depois aponte a câmera para o código, ou escreva o código aqui.",
  ],
  code: ["Code", "Código"],
  connect: ["Connect", "Conectar"],
  connecting: ["Connecting to the Mac…", "Conectando ao Mac…"],

  // The line below the title
  offline: ["No signal. What you send goes when it is back.", "Sem sinal. O que você mandar vai quando voltar."],
  looking: ["Looking for the Mac…", "Procurando o Mac…"],
  silent: [
    (seen) => `The Mac does not answer. ${seen && `${seen}. `}Is Tailscale on?`,
    (seen) => `O Mac não responde. ${seen && `${seen}. `}O Tailscale está ligado?`,
  ],
  noAnswer: ["The Mac did not answer. Try again.", "O Mac não respondeu. Tente de novo."],
};

let column = 0;

export function speak(lang) {
  column = lang.toLowerCase().startsWith("pt") ? 1 : 0;
  document.documentElement.lang = column ? "pt-BR" : "en";
}

export function say(name, ...values) {
  const word = WORDS[name][column];
  return typeof word === "function" ? word(...values) : word;
}

// "12 min", "3 h" or "2 d" since this moment, in seconds.
export function ago(at) {
  const minutes = Math.floor((Date.now() / 1000 - at) / 60);
  if (minutes < 1) return say("now");
  if (minutes < 60) return `${minutes} min`;
  return minutes < 24 * 60 ? `${Math.floor(minutes / 60)} h` : `${Math.floor(minutes / 24 / 60)} d`;
}

export function clock(at) {
  const [date, now, lang] = [new Date(at * 1000), new Date(), document.documentElement.lang];
  const day = date.toDateString() === now.toDateString() ? {} : { weekday: "short", day: "numeric", month: "short" };
  return date.toLocaleString(lang, { ...day, hour: "2-digit", minute: "2-digit" });
}
