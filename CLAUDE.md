# Printr, fork Brother QL

Fork de XNinety9/Printr qui imprime sur une Brother QL (rouleau continu 62 mm) à travers l'API de Labelburg.

## Branches
- `master` : miroir de `upstream/master`, sans commit propre au fork.
- `brother-ql` : le travail du fork. Y intégrer `upstream/master` à chaque version de l'auteur.
- Code du fork dans des fichiers à part (`src/bitmap.rs` pour le rendu, `src/labelburg.rs` pour l'envoi), retouches minimales ailleurs : on veut pouvoir proposer une PR.

## Règles
- Licence Apache 2.0. Labelburg et brother_ql_next sont sous GPL-3.0 : passer par l'API HTTP, ne rien recopier de leur code.
- Mise en page des blocs à 512 points (42 colonnes). Seul le rendu final passe à 696 points ; les photos sont tramées directement à 696.
- Labelburg est le seul à parler à l'imprimante. Un ticket déjà accepté par Labelburg n'est jamais renvoyé.
- Identifiants de dev dans `~/.config/printr-dev/.env`, hors du dépôt. Ne jamais les afficher ni les commiter.
- Conventions de l'auteur : `CONTRIBUTING.fr.md` (commentaires en français, textes de l'appli en français et en anglais).

## Commandes
- `cargo fmt && cargo clippy --all-targets && cargo test`
- Voir un ticket sans imprimante : `cargo run -- --png /tmp/ticket.png print docs/demo/tickets/matin.json`

- Imprimer par Labelburg : `PRINTR_LABELBURG` et `PRINTR_LABELBURG_PASSWORD` dans l'environnement, jamais dans les réglages de l'appli.
- Image Docker : `docker build -f deploy/labelburg/Dockerfile -t printr-labelburg:local .`, puis `docker compose up -d` dans `deploy/labelburg/` avec `PRINTR_ENV_FILE=~/.config/printr-dev/printr.env`.
- Image non publiée : Louis veut d'abord la tester. Ne pas activer GitHub Actions ni pousser sur GHCR sans son accord.

## Échecs d'envoi (`src/labelburg.rs`)
- Erreur ordinaire : rien n'est parti, la file de Printr réessaie.
- `Stalled` : accepté par Labelburg, pas encore sorti ; suivi en arrière-plan.
- `Final` : refusé, échoué ou état inconnu ; jamais renvoyé. Dans Labelburg, « Continuer » ne relance pas un ticket échoué, il débloque les suivants.

Suivi : Linear PUN-21 et ses sous-tickets.
