# Announcements

What brAInstorm says into the AIs' microphones: who speaks next (`<speaker>.<language>.s16`)
and what kind of call it is (`brief-<listener>.<language>.s16`). Raw mono s16le at 24 kHz.
They are speech in the language of the conversation, not interface text.

The announcements are under a second and the briefings ten at most: they are delay.

`generate.sh` records them again with Piper, using the voices `en_US-ljspeech-high`
(public domain recordings) and `pt_BR-faber-medium` (CC0 recordings).
