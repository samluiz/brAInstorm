//! The languages of the window: English, written in the code, and Brazilian Portuguese.
//! The choice can change while the window is open, so texts that stay on a widget are set
//! through `bind`, which sets them again.
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};

/// Code and own name of each language. The engine's announcements use the same codes.
pub const LANGUAGES: [(&str, &str); 2] = [("en", "English"), ("pt", "Português (Brasil)")];

/// Sets a text again; false once its widget is gone.
type Binding = Box<dyn Fn() -> bool>;

thread_local! {
    static PORTUGUESE: Cell<bool> = const { Cell::new(false) };
    static BINDINGS: RefCell<Vec<Binding>> = const { RefCell::new(Vec::new()) };
}

/// Changes the language, and every bound text with it.
pub fn set_language(code: &str) {
    PORTUGUESE.set(code == "pt");
    // Setting a text may bind others.
    let mut bindings = BINDINGS.take();
    bindings.retain(|set| set());
    BINDINGS.with_borrow_mut(|new| {
        bindings.append(new);
        *new = bindings;
    });
}

/// Runs `set` now and after each change of language, for as long as `object` exists.
pub fn bind<T: IsA<glib::Object>>(object: &T, set: impl Fn(&T) + 'static) {
    set(object);
    let weak = object.downgrade();
    let binding = move || weak.upgrade().map(|object| set(&object)).is_some();
    BINDINGS.with_borrow_mut(|all| all.push(Box::new(binding)));
}

/// The text in the current language. What has no translation, a name say, stays as it is.
pub fn tr(english: &str) -> &str {
    if !PORTUGUESE.get() {
        return english;
    }
    PT.iter()
        .find(|(from, _)| *from == english)
        .map_or(english, |(_, to)| to)
}

/// Marks a text kept in a constant, to be translated where it is shown.
pub const fn mark(english: &'static str) -> &'static str {
    english
}

/// Puts each value in the place of the next `{}`.
pub fn fill(template: &str, values: &[&str]) -> String {
    let mut parts = template.split("{}");
    let mut text = parts.next().unwrap_or_default().to_string();
    for (i, part) in parts.enumerate() {
        text.push_str(values.get(i).unwrap_or(&""));
        text.push_str(part);
    }
    text
}

/// "Claude and ChatGPT".
pub fn all_of(names: &[&str]) -> String {
    names.join(tr(" and "))
}

#[rustfmt::skip]
const PT: &[(&str, &str)] = &[
    (" and ", " e "),
    ("You", "Você"),
    // The state of a block.
    ("Floor", "Na vez"),
    ("Speaking", "Falando"),
    ("Has the floor", "Com a palavra"),
    ("Listening", "Ouvindo"),
    ("Not listening", "Não está ouvindo"),
    ("Held back", "Em espera"),
    ("Mic on", "Mic ligado"),
    ("Mic off", "Mic desligado"),
    ("Waiting for voice mode", "Aguardando o modo de voz"),
    ("Turn on voice mode", "Ligue o modo de voz"),
    ("Not connected", "Sem conexão"),
    ("Not open yet", "Ainda não aberto"),
    (", has the turn", ", com a palavra"),
    ("Voice level of {}", "Nível da voz: {}"),
    // The controls of a block.
    ("Open app", "Abrir app"),
    ("Show app", "Mostrar app"),
    ("Open the {} app", "Abrir o app {}"),
    ("Show the {} app", "Mostrar o app {}"),
    ("Try again", "Tentar de novo"),
    ("Use it in its own window", "Usar em janela própria"),
    ("Dismiss", "Dispensar"),
    ("Restart it", "Reiniciar"),
    ("Quit it", "Encerrar"),
    ("Back to the room", "Voltar ao canvas"),
    ("Focus on {}", "Focar em {}"),
    ("Focus on this app", "Focar neste app"),
    ("{} menu", "Menu: {}"),
    ("Collapse", "Encolher"),
    ("Collapse to a small block; the app keeps running", "Encolher para um bloco pequeno; o app continua rodando"),
    ("Restart app", "Reiniciar app"),
    ("Close app", "Fechar app"),
    ("Open app here", "Abrir app aqui"),
    ("Move to its own window", "Mover para janela própria"),
    ("Open in its own window", "Abrir em janela própria"),
    ("Drag to resize", "Arraste para redimensionar"),
    ("Starting {}…", "Abrindo {}…"),
    ("Show {} at full size", "Mostrar {} em tamanho real"),
    ("Conversation room", "Canvas da conversa"),
    ("This app has the keyboard. Click the background to take it back.", "O teclado está com este app. Clique no fundo para recuperá-lo."),
    // The first run.
    ("Just talk", "É só falar"),
    ("done", "feito"),
    ("next", "agora"),
    ("later", "depois"),
    ("While brAInstorm is open it takes over the audio of these apps.", "Enquanto o brAInstorm está aberto, o áudio desses apps passa por ele."),
    // The sentence and its button.
    ("Open {}", "Abra {}"),
    ("Turn on voice mode in {}", "Ligue o modo de voz em {}"),
    ("Preparing the audio…", "Preparando o áudio…"),
    ("Only {} can hear you", "Só {} ouve você"),
    ("Nobody can hear you", "Ninguém ouve você"),
    ("They hear you, not each other", "Ouvem você, mas não um ao outro"),
    ("{} is talking. They don't hear each other", "{} está falando. Um não ouve o outro"),
    ("Say something to start", "Diga algo para começar"),
    ("{} has the floor", "{} está com a palavra"),
    ("Listening to you", "Ouvindo você"),
    ("Everyone is listening", "Todos ouvindo"),
    (" · echo cancellation is off", " · cancelamento de eco desligado"),
    ("Keys go to {}. Click the background to take them back.", "O teclado está com {}. Clique no fundo para recuperá-lo."),
    ("Start", "Iniciar"),
    ("Stop", "Parar"),
    ("Nobody hears you", "Ninguém ouve você"),
    ("Nobody hears you (Escape)", "Ninguém ouve você (Esc)"),
    ("Hands-free: everyone hears everyone, and you can cut in by talking (F4)", "Mãos livres: todos se ouvem, e basta falar para interromper (F4)"),
    // The menu and the shortcuts.
    ("Main menu", "Menu principal"),
    ("Talk only to {}", "Falar só com {}"),
    ("Talk only to Claude", "Falar só com Claude"),
    ("Talk only to ChatGPT", "Falar só com ChatGPT"),
    ("Only Claude", "Só Claude"),
    ("Only ChatGPT", "Só ChatGPT"),
    ("Separately", "Separados"),
    ("Conversation", "Conversa"),
    ("Talk to everyone, separately", "Falar com os dois, separados"),
    ("Talk to everyone without them hearing each other", "Falar com os dois sem que um ouça o outro"),
    ("Start the conversation", "Iniciar a conversa"),
    ("Hands-free: everyone hears everyone", "Mãos livres: todos se ouvem"),
    ("Stop: nobody hears you", "Parar: ninguém ouve você"),
    ("View", "Visualização"),
    ("Fit view", "Ajustar à janela"),
    ("Zoom in", "Ampliar"),
    ("Zoom out", "Reduzir"),
    ("Actual size", "Tamanho real"),
    ("Rearrange blocks", "Reorganizar blocos"),
    ("Language", "Idioma"),
    ("Keyboard shortcuts", "Atalhos de teclado"),
    ("About brAInstorm", "Sobre o brAInstorm"),
    ("In this window", "Nesta janela"),
    ("From any window", "Em qualquer janela"),
    ("While an app inside a block has the keyboard, every key goes to it, these included. Click the background to take the keyboard back. The shortcuts that work from any window keep working.",
     "Enquanto um app dentro de um bloco está com o teclado, todas as teclas vão para ele, inclusive estas. Clique no fundo para recuperar o teclado. Os atalhos de qualquer janela continuam funcionando."),
    ("Waiting for the desktop to allow them.", "Aguardando a permissão do sistema."),
    ("no key assigned", "sem tecla definida"),
    ("The desktop did not allow any global shortcut.", "O sistema não permitiu nenhum atalho global."),
    ("The desktop ended the shortcut session.", "O sistema encerrou a sessão de atalhos."),
    ("Not available ({}). The desktop may require brAInstorm to be installed with its desktop file.",
     "Indisponível ({}). O sistema pode exigir que o brAInstorm esteja instalado no menu de aplicativos."),
    ("Not available on this desktop ({}).", "Indisponível neste sistema ({})."),
    ("Talk out loud with Claude and ChatGPT, and let them hear each other.\n\nbrAInstorm is independent: it is not affiliated with or endorsed by Anthropic or OpenAI. Claude is a trademark of Anthropic and ChatGPT of OpenAI.",
     "Converse em voz alta com o Claude e o ChatGPT, e deixe que um ouça o outro.\n\nO brAInstorm é independente: não é afiliado à Anthropic nem à OpenAI, nem endossado por elas. Claude é marca da Anthropic, e ChatGPT, da OpenAI."),
    // Newer versions.
    ("Check for updates", "Buscar atualizações"),
    ("Update to {}", "Atualizar para {}"),
    ("Downloading… {}%", "Baixando… {}%"),
    ("Restart to update", "Reiniciar para atualizar"),
    ("brAInstorm is up to date.", "O brAInstorm está atualizado."),
    ("Could not check for updates: {}", "Não foi possível buscar atualizações: {}"),
    ("Could not update: {}", "Não foi possível atualizar: {}"),
    // Closing.
    ("Close brAInstorm?", "Fechar o brAInstorm?"),
    ("Cancel", "Cancelar"),
    ("Close", "Fechar"),
    ("{} is open inside brAInstorm and will close too.", "{} está aberto dentro do brAInstorm e também vai fechar."),
    ("{} are open inside brAInstorm and will close too.", "{} estão abertos dentro do brAInstorm e também vão fechar."),
    ("Closing: returning the apps to their normal audio…", "Fechando: devolvendo o áudio normal aos apps…"),
    // The engine.
    ("Connecting to the engine…", "Conectando ao motor de áudio…"),
    ("Connecting…", "Conectando…"),
    ("Could not start the engine", "Não foi possível iniciar o motor de áudio"),
    ("Could not run `brainstorm start`: {}", "Não foi possível executar `brainstorm start`: {}"),
    ("The connection to the engine was lost", "A conexão com o motor de áudio caiu"),
    ("The engine stopped unexpectedly", "O motor de áudio parou inesperadamente"),
    ("The daemon did not answer in time.", "O motor não respondeu a tempo."),
    ("The daemon closed the connection.", "O motor encerrou a conexão."),
    ("The daemon this window was connected to has stopped.", "O motor a que esta janela estava conectada parou."),
    ("The daemon ended without a message ({}).", "O motor terminou sem nenhuma mensagem ({})."),
    // The apps.
    ("{} is already open in its own window. Close it there to use it here.", "{} já está aberto em janela própria. Feche-o lá para usá-lo aqui."),
    ("{} is still open in its own window. Close it there to use it here.", "{} ainda está aberto em janela própria. Feche-o lá para usá-lo aqui."),
    ("{} cannot be shown inside brAInstorm: {}", "Não é possível mostrar {} dentro do brAInstorm: {}"),
    ("Could not start {}: {}", "Não foi possível abrir {}: {}"),
    ("Could not open {}: {}", "Não foi possível abrir {}: {}"),
    ("{} closed its window but is still running.", "{} fechou a janela, mas continua rodando."),
    ("{} ended before showing a window ({}). If it is open somewhere else, close it there and try again.",
     "{} terminou antes de mostrar uma janela ({}). Se estiver aberto em outro lugar, feche-o lá e tente de novo."),
    ("{} stopped unexpectedly ({}).", "{} parou inesperadamente ({})."),
    ("The {} desktop app was not found ({})", "O app {} para desktop não foi encontrado ({})"),
    ("The command in {} is not valid", "O comando em {} não é válido"),
    ("Unknown provider: {}", "Provedor desconhecido: {}"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::Path;

    /// The literals given to `tr` and `mark` in a source file.
    fn marked(source: &str) -> Vec<String> {
        let mut found = Vec::new();
        for call in ["tr(", "mark("] {
            for (at, _) in source.match_indices(call) {
                let before = source[..at].chars().next_back();
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let Some(text) = source[at + call.len()..].trim_start().strip_prefix('"') else {
                    continue;
                };
                let mut literal = String::new();
                let mut chars = text.chars().peekable();
                while let Some(c) = chars.next().filter(|c| *c != '"') {
                    match (c, c == '\\') {
                        (_, false) => literal.push(c),
                        _ => match chars.next().expect("an escape") {
                            'n' => literal.push('\n'),
                            '\n' => while chars.next_if(|c| c.is_whitespace()).is_some() {},
                            c => literal.push(c),
                        },
                    }
                }
                found.push(literal);
            }
        }
        found
    }

    fn sources(dir: &Path, into: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, into);
            } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("i18n.rs") {
                into.push(std::fs::read_to_string(path).unwrap());
            }
        }
    }

    #[test]
    fn everything_shown_is_translated_and_nothing_else() {
        let mut files = Vec::new();
        sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        let used: BTreeSet<String> = files.iter().flat_map(|s| marked(s)).collect();
        let mut known: BTreeSet<String> = PT.iter().map(|(en, _)| en.to_string()).collect();
        assert_eq!(known.len(), PT.len(), "a text is there twice");
        // Said by `all_of`, and the user's name, which comes from the engine.
        for own in [" and ", "You"] {
            assert!(known.remove(own));
        }
        let missing: Vec<_> = used.difference(&known).collect();
        let unused: Vec<_> = known.difference(&used).collect();
        assert!(missing.is_empty(), "not translated: {missing:#?}");
        assert!(unused.is_empty(), "not used: {unused:#?}");
    }

    #[test]
    fn translations_keep_their_values() {
        for (en, pt) in PT {
            assert_eq!(en.matches("{}").count(), pt.matches("{}").count(), "{en}");
        }
        assert_eq!(fill("{} and {}.", &["a", "b"]), "a and b.");
    }

    #[test]
    fn the_language_can_change() {
        assert_eq!(tr("Listening"), "Listening");
        set_language("pt");
        assert_eq!((tr("Listening"), tr("Claude")), ("Ouvindo", "Claude"));
        assert_eq!(all_of(&["Claude", "ChatGPT"]), "Claude e ChatGPT");
        set_language("en");
        assert_eq!(tr("Listening"), "Listening");
    }
}
