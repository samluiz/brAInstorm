#!/usr/bin/env python3
"""Writes site/pt/index.html, the Portuguese page, from site/index.html.

Usage: scripts/site-pt.py [--check]
Every text of the page is in TEXTS. A text that is missing here, or no longer in the page,
is an error, so the two pages cannot drift apart. The texts of the miniature are in
site/main.js. --check only says whether the written page is up to date.
"""
import re
import sys
from html.parser import HTMLParser
from pathlib import Path

SITE = Path(__file__).resolve().parent.parent / "site"

# Same in both languages: names, code and numbers.
SAME = {
    "brAInstorm", "Claude", "ChatGPT", "Claude Desktop", "ChatGPT Desktop", "WebRTC",
    "ai-claude-out", "ai-gpt-out", "mic-gpt", "mic-claude", "echo-clean", "echo-reference",
    "x86_64", "SIL Open Font License", "Fedora 40+, Ubuntu 24.04+, Debian 13, Arch, openSUSE Tumbleweed",
}

TEXTS = {
    # Head
    "brAInstorm: talk out loud with Claude and ChatGPT at once": "brAInstorm: converse em voz alta com o Claude e o ChatGPT ao mesmo tempo",
    "A Linux app where you, Claude and ChatGPT talk out loud, hands-free. They hear you, hear each other, and stop when you speak.": "Um app para Linux em que você, o Claude e o ChatGPT conversam em voz alta, sem usar as mãos. Eles ouvem você, ouvem um ao outro e param quando você fala.",
    "brAInstorm: just talk. They stop.": "brAInstorm: é só falar. Eles param.",
    "You, Claude and ChatGPT in one conversation, out loud and hands-free. A Linux desktop app.": "Você, o Claude e o ChatGPT numa só conversa, em voz alta e sem usar as mãos. Um app para Linux.",
    "Just talk. They stop. Three waveforms: Claude, you and ChatGPT.": "É só falar. Eles param. Três formas de onda: Claude, você e ChatGPT.",
    # Top
    "Skip to content": "Pular para o conteúdo",
    "brAInstorm, top of page": "brAInstorm, topo da página",
    "Page": "Página",
    "How it feels": "Como é usar",
    "Under the hood": "Por dentro",
    "Get it": "Baixar",
    "Just talk.": "É só falar.",
    "They stop.": "Eles param.",
    "brAInstorm is a Linux app where you, Claude and ChatGPT talk out loud, hands-free: they hear you, hear each other, and stop when you speak.": "O brAInstorm é um app para Linux em que você, o Claude e o ChatGPT conversam em voz alta, sem usar as mãos: eles ouvem você, ouvem um ao outro e param quando você fala.",
    "Download for Linux": "Baixar para Linux",
    "This miniature is silent and scripted. Press": "Esta miniatura é muda e segue um roteiro. Aperte",
    "Talk": "Falar",
    "while one of them is mid-sentence.": "enquanto um deles está no meio da frase.",
    # Miniature
    "Playable miniature of the brAInstorm canvas": "Miniatura interativa do canvas do brAInstorm",
    "Conversation": "Conversa",
    "Hot dogs": "Cachorro-quente",
    "Cat names": "Nome de gata",
    "Flaky test": "Teste instável",
    "Floor:": "Com a palavra:",
    "open": "ninguém",
    "listening": "ouvindo",
    "You": "Você",
    "Captions": "Legendas",
    "Quick one. Is a hot dog a sandwich?": "Uma rápida: cachorro-quente é sanduíche?",
    "Structurally, I'd say yes. Bread, filling, bread. The hinge is a technicality.": "Estruturalmente, eu diria que sim. Pão, recheio, pão. A dobradiça é um detalhe técnico.",
    "The hinge is the whole point. By that logic a taco is a sandwich with ambitions.": "A dobradiça é a questão toda. Por essa lógica, um taco é um sanduíche com ambições.",
    "Cut in whenever you like.": "Interrompa quando quiser.",
    "Pause": "Pausar",
    "The playable version needs JavaScript. Above is how a conversation starts.": "A versão interativa precisa de JavaScript. Acima, o começo de uma conversa.",
    # How it feels
    "They know who is talking.": "Eles sabem quem está falando.",
    "Voice apps can't tell one voice from another. So before the other AI's words arrive, each one hears a short recorded cue with a name. When you answer whoever just spoke, there is no cue at all.": "Apps de voz não distinguem uma voz da outra. Por isso, antes da fala da outra IA, cada uma ouve um aviso curto, gravado, com um nome. Quando você responde a quem acabou de falar, não há aviso nenhum.",
    "Claude's sentence reaches ChatGPT after a spoken cue, then catches up by playing slightly faster.": "A frase do Claude chega ao ChatGPT depois de um aviso falado e recupera o atraso tocando um pouco mais rápido.",
    "Claude says": "Claude diz",
    "ChatGPT hears": "ChatGPT ouve",
    "“From Claude:”": "“O Claude diz:”",
    "a little faster, until it is live again": "mais rápido, até alcançar",
    "Interrupt whenever.": "Interrompa a qualquer hora.",
    "Start speaking and whoever is talking stops, and the rest of that sentence is dropped. A short noise, like a tap on the desk, does not count.": "Comece a falar e quem estiver falando para; o resto da frase é descartado. Um barulho curto, como uma batida na mesa, não conta.",
    "A short tap is ignored. When you speak, ChatGPT stops after 150 milliseconds and the rest of its sentence is never heard.": "Uma batida curta é ignorada. Quando você fala, o ChatGPT para depois de 150 milissegundos, e o resto da frase nunca é ouvido.",
    "never said": "nunca dito",
    "a tap: ignored": "batida: ignorada",
    "150 ms in: it stops": "em 150 ms, ele para",
    "No headphones.": "Sem fones.",
    "Leave the speakers on. Echo cancellation removes the assistants' own voices from your microphone, so what gets through is you.": "Deixe as caixas de som ligadas. O cancelamento de eco tira do seu microfone as vozes dos assistentes, e o que passa é você.",
    "The speakers play Claude and ChatGPT, the microphone picks up both plus you, and only you get through.": "As caixas tocam o Claude e o ChatGPT, o microfone capta os dois e você, e só você passa.",
    "Speakers play": "Caixas tocam",
    "Mic picks up": "Mic capta",
    "AIs get from it": "IAs recebem",
    # Under the hood
    "A Rust daemon owns virtual PipeWire microphones and a mixer per AI. A floor state machine decides who is linked to whom. A GTK4 canvas with a nested Wayland compositor holds the real apps, signed in to your own accounts: no API keys, no servers of ours. Audio is routed on your machine; the apps send it to their providers as they always do.": "Um daemon em Rust controla microfones virtuais do PipeWire e um mixer por IA. Uma máquina de estados decide de quem é a palavra e quem se liga a quem. Um canvas em GTK4, com um compositor Wayland aninhado, abriga os apps de verdade, conectados às suas próprias contas: sem chaves de API, sem servidores nossos. O áudio é roteado na sua máquina; os apps o enviam aos provedores como sempre fizeram.",
    "Four routes through PipeWire": "Quatro rotas pelo PipeWire",
    "Claude's voice": "A voz do Claude",
    "ChatGPT's voice": "A voz do ChatGPT",
    "Your voice": "A sua voz",
    "To your ears": "Até os seus ouvidos",
    "Claude app": "App Claude",
    "ChatGPT app": "App ChatGPT",
    "voice mode": "modo de voz",
    "virtual sink": "saída virtual",
    "Mixer for ChatGPT": "Mixer do ChatGPT",
    "Mixer for Claude": "Mixer do Claude",
    "cue, then voice": "aviso, depois voz",
    "virtual microphone": "microfone virtual",
    "hears Claude": "ouve o Claude",
    "hears ChatGPT": "ouve o ChatGPT",
    "Real microphone": "Microfone real",
    "you, plus the room": "você e o ambiente",
    "Echo canceller": "Cancelador de eco",
    "just you": "só você",
    "Both mixers": "Os dois mixers",
    "cue only if needed": "aviso só se preciso",
    "Both apps": "Os dois apps",
    "hear you": "ouvem você",
    "Both AI voices": "As vozes das IAs",
    "one at a time": "uma de cada vez",
    "what gets cancelled": "o que é cancelado",
    "Loudspeakers": "Caixas de som",
    "no headphones": "sem fones",
    "Who is linked to whom during a hands-free conversation": "Quem se liga a quem durante a conversa",
    "Floor": "Com a palavra",
    "The AIs hear": "As IAs ouvem",
    "Open": "Ninguém",
    "You, both of them": "Você, as duas",
    "Both AIs": "As duas IAs",
    "You; ChatGPT also hears Claude": "Você; o ChatGPT também ouve o Claude",
    "Claude only": "Só o Claude",
    "You; Claude also hears ChatGPT": "Você; o Claude também ouve o ChatGPT",
    "ChatGPT only": "Só o ChatGPT",
    "Four hard problems": "Quatro problemas difíceis",
    "Echo, with no headphones": "Eco, sem fones",
    "Loudspeakers feed both assistants straight back into your microphone. Their voices reach the speakers only through a reference node, which PipeWire's WebRTC canceller subtracts from what the mic hears (other sounds on your machine are not cancelled).": "As caixas de som devolvem os dois assistentes direto para o seu microfone. As vozes só chegam às caixas por um nó de referência, que o cancelador WebRTC do PipeWire subtrai do que o microfone ouve (outros sons da máquina não são cancelados).",
    "Saying who is speaking": "Dizer quem está falando",
    "To a voice app, the other assistant sounds like just another person, or like you. Each AI gets its own mixer that plays a recorded name cue on a change of speaker, holds the voice until the cue ends, then catches up by playing it slightly faster at the same pitch, so no word is lost. Measured on simulated devices: the cue takes under a second, yet the last word of a five-second reply arrives only 70 ms late.": "Para um app de voz, o outro assistente soa como mais uma pessoa, ou como você. Cada IA tem o seu próprio mixer, que toca um aviso gravado com o nome quando muda quem fala, segura a voz até o aviso acabar e depois recupera o atraso tocando um pouco mais rápido, no mesmo tom, sem perder nenhuma palavra. Medido em dispositivos simulados: o aviso leva menos de um segundo, mas a última palavra de uma resposta de cinco segundos chega só 70 ms atrasada.",
    "Two assistants that always answer": "Dois assistentes que sempre respondem",
    "Both will reply to anything, including each other, at the same time. The first to answer takes the floor, the other is kept off the speakers until it hears the holder and gives up, and your voice takes the floor from either after 150 ms of speech.": "Os dois respondem a tudo, inclusive um ao outro, ao mesmo tempo. O primeiro a responder fica com a palavra; o outro não sai nas caixas até ouvir quem está falando e desistir. E a sua voz toma a palavra de qualquer um depois de 150 ms de fala.",
    "Other apps' windows, inside ours": "Janelas de outros apps dentro da nossa",
    "Wayland gives a program no way to grab another program's window. So the canvas is a small compositor itself (Casilda, patched for GTK 4.14, with wlroots 0.20 linked in) that runs the real desktop app in its block, without reading what it draws or injecting input.": "O Wayland não deixa um programa capturar a janela de outro. Então o próprio canvas é um pequeno compositor (Casilda, adaptada para o GTK 4.14, com o wlroots 0.20 embutido) que roda o app de verdade dentro do bloco, sem ler o que ele desenha nem simular teclado ou mouse.",
    # The canvas
    "The canvas itself": "O canvas",
    "The brAInstorm window: Claude is speaking, its voice travels along an arrow to ChatGPT, which listens, and your block is below them.": "A janela do brAInstorm: o Claude está falando, a voz dele segue por uma seta até o ChatGPT, que ouve, e o seu bloco fica abaixo dos dois.",
    "The canvas while Claude speaks and ChatGPT listens.": "O canvas enquanto o Claude fala e o ChatGPT ouve.",
    # Get it
    "Download the AppImage": "Baixar o AppImage",
    "x86_64 Linux. One file, make it executable, run it.": "Linux x86_64. Um arquivo só: torne-o executável e abra.",
    "Distributions": "Distribuições",
    "Processor": "Processador",
    "Audio": "Áudio",
    "PipeWire. A microphone and loudspeakers are enough.": "PipeWire. Um microfone e caixas de som bastam.",
    "Language": "Idioma",
    "English and Brazilian Portuguese": "Português do Brasil e inglês",
    "Bring your own": "Por sua conta",
    "Claude Desktop and ChatGPT Desktop, with your own accounts and voice mode": "Claude Desktop e ChatGPT Desktop, com as suas contas e modo de voz",
    # Foot
    "Made by Samuel Luiz": "Feito por Samuel Luiz",
    "brAInstorm is an independent project, not affiliated with or endorsed by Anthropic or OpenAI. Claude is a trademark of Anthropic; ChatGPT is a trademark of OpenAI.": "O brAInstorm é um projeto independente, sem afiliação com a Anthropic ou a OpenAI nem endosso delas. Claude é marca da Anthropic; ChatGPT é marca da OpenAI.",
    "Set in Bricolage Grotesque, under the": "Composto em Bricolage Grotesque, sob a",
}

# Markup that differs: (English page, Portuguese page).
MARKUP = [
    ('<html lang="en">', '<html lang="pt-BR">'),
    ('<link rel="canonical" href="https://brainstorm.samluiz.com/">', '<link rel="canonical" href="https://brainstorm.samluiz.com/pt/">'),
    ('<meta property="og:url" content="https://brainstorm.samluiz.com/">', '<meta property="og:url" content="https://brainstorm.samluiz.com/pt/">'),
    ('<meta property="og:locale" content="en_US">', '<meta property="og:locale" content="pt_BR">'),
    ("/assets/og.png", "/assets/og-pt.png"),
    ('"assets/app.png"', '"assets/app-pt.png"'),
    ('<a href="pt/" lang="pt-BR" hreflang="pt-BR" data-lang="pt">Português</a>', '<a href="../" lang="en" hreflang="en" data-lang="en">English</a>'),
]
ATTRIBUTES = {"alt", "aria-label", "content"}


class Texts(HTMLParser):
    """Collects what a reader of the page can see or hear."""

    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.found, self.skip = set(), 0

    def add(self, text):
        text = text.replace("\u00a0", " ").strip()
        if re.search(r"[^\W\d_]{2}", text):
            self.found.add(text)

    def handle_starttag(self, tag, attrs):
        self.skip += tag in ("script", "style")
        attrs = dict(attrs)
        if "data-lang" in attrs:
            self.skip_link = True
        named = attrs.get("name") in ("description",)
        for name in ATTRIBUTES & attrs.keys():
            if name != "content" or named or attrs.get("property") in ("og:title", "og:description", "og:image:alt"):
                self.add(attrs[name])

    def handle_endtag(self, tag):
        self.skip -= tag in ("script", "style")
        self.skip_link = False

    skip_link = False

    def handle_data(self, data):
        if not self.skip and not self.skip_link:
            self.add(data)


def main():
    page = (SITE / "index.html").read_text()
    parser = Texts()
    parser.feed(page)
    missing = parser.found - TEXTS.keys() - SAME
    unused = TEXTS.keys() - parser.found
    if missing or unused:
        sys.exit(f"not translated: {sorted(missing)}\nnot in the page: {sorted(unused)}")

    for old, new in MARKUP:
        if page.count(old) != 1:
            sys.exit(f"expected once in the page: {old}")
        page = page.replace(old, new)

    # Whole texts only: between tags, or a whole attribute.
    def between(match):
        before, text, after = match.groups()
        new = TEXTS.get(text.replace("&nbsp;", " "))
        return before + (new.replace("70 ms", "70&nbsp;ms").replace("150 ms", "150&nbsp;ms") if new else text) + after

    script = re.compile(r"(<(script|style)\b.*?</\2>)", re.S)
    pieces = script.split(page)
    for i in range(0, len(pieces), 3):
        piece = re.sub(r"(>\s*)([^<>\s][^<>]*?)(\s*(?=<))", between, pieces[i])
        pieces[i] = re.sub(r'((?:alt|aria-label|content)=")([^"]*)(")', between, piece)
    page = "".join(p for i, p in enumerate(pieces) if i % 3 != 2)
    page = re.sub(r'((?:href|src|srcset)=")(assets/|style\.css|main\.js)', r"\1../\2", page)
    page = page.replace("<head>", "<head>\n<!-- Written by scripts/site-pt.py from ../index.html: do not edit. -->", 1)

    out = SITE / "pt" / "index.html"
    if "--check" in sys.argv:
        if not out.exists() or out.read_text() != page:
            sys.exit("site/pt/index.html is out of date: run scripts/site-pt.py")
        return
    out.parent.mkdir(exist_ok=True)
    out.write_text(page)


main()
