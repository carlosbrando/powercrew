//! The agents that are open, and those that would not ask us first.

use powercrew_core::classify::AGENTS;
use powercrew_core::kinds::AGENT;

use super::{Check, Exam, Group, names, outside};
use crate::text::{Lang, size};

const GROUP: Group = Group::Agents;

pub fn open(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "agents.open");
    let agents: Vec<_> = exam.machine().seen.iter().filter(|seen| seen.kind == AGENT).collect();
    if agents.is_empty() {
        return Some(Check::ok(GROUP, id, lang.pick("No agent is open now.", "Nenhum agente aberto agora.")));
    }
    let codex = agents.iter().filter(|seen| seen.codex).count();
    let claude = agents.len() - codex;
    let counts = [(claude, "claude"), (codex, "codex")].into_iter().filter(|(count, _)| *count > 0);
    let open: Vec<String> = counts.map(|(count, name)| format!("{count} `{name}`")).collect();
    let open = open.join(lang.pick(" and ", " e "));
    let used = size(lang, agents.iter().map(|seen| seen.used).sum());
    let said = match lang {
        Lang::En => format!("Open now: {open}, using {used} of memory in all."),
        Lang::Pt => format!("Abertos agora: {open}, usando {used} de memória ao todo."),
    };
    Some(Check::ok(GROUP, id, said))
}

/// The Orchestrator app keeps copies of the agents of its own and prefers them to the `PATH`, where our links are.
pub fn orchestrator(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "agents.orchestrator");
    let copies = exam.places.orchestrator.join("harnesses/bin");
    let own: Vec<&str> = AGENTS.iter().copied().filter(|name| outside::is_program(&copies.join(name))).collect();
    if !own.is_empty() {
        let own = names(lang, &own);
        let said = match lang {
            Lang::En => format!(
                "The Orchestrator app opens its own copy of {own}. The service still counts these agents, \
                 but it cannot refuse a new one when memory is short."
            ),
            Lang::Pt => format!(
                "O app Orchestrator abre a própria cópia de {own}. O serviço continua contando esses agentes, \
                 mas não consegue recusar um novo quando falta memória."
            ),
        };
        let fix = lang.pick(
            "Nothing is broken. Before opening many agents in Orchestrator, see how many fit in the table above.",
            "Nada está quebrado. Antes de abrir muitos agentes no Orchestrator, veja na tabela acima quantos cabem.",
        );
        return Some(Check::attention(GROUP, id, said, fix));
    }
    if exam.places.orchestrator.is_dir() {
        let said = lang.pick(
            "The Orchestrator app opens the same agents as the shell.",
            "O app Orchestrator abre os mesmos agentes que o terminal.",
        );
        return Some(Check::ok(GROUP, id, said));
    }
    let said = lang.pick("The Orchestrator app was not found.", "O app Orchestrator não foi encontrado.");
    Some(Check::not_checked(GROUP, id, said))
}
