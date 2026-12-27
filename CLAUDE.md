# Printr, fork Brother QL

Fork de XNinety9/Printr qui imprime sur une Brother QL (rouleau continu 62 mm) à travers l'API de Labelburg.

## Branches
- `master` : miroir de `upstream/master`, sans commit propre au fork.
- `brother-ql` : le travail du fork. Y intégrer `upstream/master` à chaque version de l'auteur.
- Code du fork dans des fichiers à part (`src/bitmap.rs`), retouches minimales ailleurs : on veut pouvoir proposer une PR.

## Règles
- Licence Apache 2.0. Labelburg et brother_ql_next sont sous GPL-3.0 : passer par l'API HTTP, ne rien recopier de leur code.
- Mise en page des blocs à 512 points (42 colonnes). Seul le rendu final passe à 696 points ; les photos sont tramées directement à 696.
- Labelburg est le seul à parler à l'imprimante. Un ticket déjà accepté par Labelburg n'est jamais renvoyé.
- Identifiants de dev dans `~/.config/printr-dev/.env`, hors du dépôt. Ne jamais les afficher ni les commiter.
- Conventions de l'auteur : `CONTRIBUTING.fr.md` (commentaires en français, textes de l'appli en français et en anglais).

## Commandes
- `cargo fmt && cargo clippy --all-targets && cargo test`
- Voir un ticket sans imprimante : `cargo run -- --png /tmp/ticket.png print docs/demo/tickets/matin.json`

Suivi : Linear PUN-21 et ses sous-tickets.
