# M1 : mesurer les temps de chargement et le rythme des besoins

PR « mesure seule » du préchargement par valeur attendue
(`docs/explorations/budget-preload-by-expected-value.md`, §6 et §8). Rien ne change
dans le décideur : mêmes décisions, mêmes digests, mêmes condensés `budget_sim`. Ce
que le moteur mesure n'entre jamais dans `decide`.

## Ce qui est mesuré

Une charge passe par trois attentes, mesurées chacune dans le temps des pas
(`StepRecord::now`, donc à la résolution d'un pas, et sans horloge propre : le même code
mesure dans un navigateur).

| Étape | De | À | Où c'est compté |
|---|---|---|---|
| file (`queue`) | la première fois que la ressource est classée pour un chargement (pour un besoin : depuis qu'elle est devenue un besoin) | le pas où `decide` la démarre | l'horloge de file du moteur (`timings::QueueClock`), tenue là où l'ensemble du travail change (`update_jobs`) |
| service (`service`) | le démarrage | l'événement `on_loaded` de l'hôte | le suiveur du `BudgetMeter` (`timings::TimingTracker`) |
| téléversement (`upload`) | `on_loaded` | `on_drawable` | idem |

- Par **classe** et par **niveau** (niveau propre du drapé pour un drapé).
- La file est ventilée par **nature** (`kind` = besoin ou préchargement) ; le service par
  **source** (`local` ou `network`) ; le téléversement par nature de départ.
- Les besoins qui arrivent : `tuile_budget_load_arrivals_total{class,kind}` compte les
  ressources classées pour un chargement pour la première fois ; un préchargement qui
  devient besoin recompte, comme besoin. Le pic par seconde
  (`need_arrivals_peak_per_s`, fenêtres de 1 s) et le besoin dans le système (`need_in_system_peak`,
  besoin classé ou en vol) donnent `λ` et `L` de la loi de Little, depuis la dernière
  publication.
- Les chargements démarrés puis annulés ou en échec avant d'atterrir :
  `load_aborted_total{class,kind}`.

Séries (préfixe `tuile_budget_`), toutes à étiquettes fermées :

```
load_queue_ms_bucket{class,level,kind,le}   load_queue_ms_count   load_queue_ms_sum
load_service_ms_bucket{class,level,source,le}  …_count  …_sum
load_upload_ms_bucket{class,level,kind,le}  …_count  …_sum
load_arrivals_total{class,kind}      load_aborted_total{class,kind}
need_arrivals_peak_per_s{class}      need_in_system_peak{class}
```

`le` est en millisecondes entières : `0, 1, 3, 7, … 65535, +Inf` (le seau `i` contient les
attentes d'au plus `2^i − 1` ms). Ce sont des compteurs cumulatifs : `rate()` et
`histogram_quantile()` s'appliquent tels quels. `_sum` est en ms. Une cellule (classe,
niveau, nature) n'existe qu'à partir de sa première attente, et ses seaux s'arrêtent au
dernier seau non vide, puis `+Inf`.

## Requêtes (Prometheus, `job="tuile-viewer"`)

Quantiles du service, par classe (la durée du transfert et du décodage vus du budget) :

```promql
histogram_quantile(0.5,  sum by (le, class) (rate(tuile_budget_load_service_ms_bucket{job="tuile-viewer"}[5m])))
histogram_quantile(0.95, sum by (le, class) (rate(tuile_budget_load_service_ms_bucket{job="tuile-viewer"}[5m])))
histogram_quantile(0.99, sum by (le, class, level) (rate(tuile_budget_load_service_ms_bucket{job="tuile-viewer"}[5m])))
```

Attente en file d'un besoin, par classe (la part qu'une réserve peut supprimer) :

```promql
histogram_quantile(0.95, sum by (le, class) (rate(tuile_budget_load_queue_ms_bucket{job="tuile-viewer",kind="need"}[5m])))
# besoin contre préchargement, au même niveau
histogram_quantile(0.95, sum by (le, kind) (rate(tuile_budget_load_queue_ms_bucket{job="tuile-viewer",class="drape",level="14"}[5m])))
```

Part de file, de service et de téléversement dans le temps total d'un besoin (moyennes en ms) :

```promql
sum by (class) (rate(tuile_budget_load_queue_ms_sum{job="tuile-viewer",kind="need"}[5m]))
  / sum by (class) (rate(tuile_budget_load_queue_ms_count{job="tuile-viewer",kind="need"}[5m]))
sum by (class) (rate(tuile_budget_load_service_ms_sum{job="tuile-viewer"}[5m]))
  / sum by (class) (rate(tuile_budget_load_service_ms_count{job="tuile-viewer"}[5m]))
sum by (class) (rate(tuile_budget_load_upload_ms_sum{job="tuile-viewer",kind="need"}[5m]))
  / sum by (class) (rate(tuile_budget_load_upload_ms_count{job="tuile-viewer",kind="need"}[5m]))
```

Transfert contre décodage : le service contient le transfert (mesuré par les récupérateurs,
`tuile_tiles_fetch_seconds{source,kind}`) et ce qui reste (décodage, file du pool, remise
à la boucle). Le reste se lit **par différence de moyennes**, il n'est pas mesuré seul :

```promql
# drapés : service moyen − récupération moyenne (ms)
sum(rate(tuile_budget_load_service_ms_sum{job="tuile-viewer",class="drape",source="network"}[5m]))
  / sum(rate(tuile_budget_load_service_ms_count{job="tuile-viewer",class="drape",source="network"}[5m]))
- 1000 * sum(rate(tuile_tiles_fetch_seconds_sum{job="tuile-viewer",source="upstream",kind="image"}[5m]))
  / sum(rate(tuile_tiles_fetch_seconds_count{job="tuile-viewer",source="upstream",kind="image"}[5m]))
# retard de la boucle entre l'atterrissage et la prise en compte
rate(tuile_arrival_wait_seconds_sum{job="tuile-viewer"}[5m]) / rate(tuile_arrival_wait_seconds_count{job="tuile-viewer"}[5m])
```

Rythme des besoins et dimensionnement de la réserve (loi de Little, `L = λ · W`) :

```promql
# λ : besoins qui arrivent par seconde, par classe
sum by (class) (rate(tuile_budget_load_arrivals_total{job="tuile-viewer",kind="need"}[1m]))
# pic par seconde sur la fenêtre
max by (class) (max_over_time(tuile_budget_need_arrivals_peak_per_s{job="tuile-viewer"}[$__range]))
# W : service moyen d'un besoin (s)
sum by (class) (rate(tuile_budget_load_service_ms_sum{job="tuile-viewer"}[1m]))
  / sum by (class) (rate(tuile_budget_load_service_ms_count{job="tuile-viewer"}[1m])) / 1000
# L = λ · W : emplacements à garder pour le besoin (moyenne)
sum by (class) (rate(tuile_budget_load_arrivals_total{job="tuile-viewer",kind="need"}[1m]))
  * on (class) sum by (class) (rate(tuile_budget_load_service_ms_sum{job="tuile-viewer"}[1m]))
  / sum by (class) (rate(tuile_budget_load_service_ms_count{job="tuile-viewer"}[1m])) / 1000
# L observé, en pic
max by (class) (max_over_time(tuile_budget_need_in_system_peak{job="tuile-viewer"}[$__range]))
```

Gaspillage : `rate(tuile_budget_load_aborted_total{kind="prefetch"}[5m])` contre
`rate(tuile_budget_load_arrivals_total{kind="prefetch"}[5m])`.

Comparer deux révisions : ajouter `vcs_ref_head_revision` aux `by (...)`.

## Ce qui n'est PAS mesuré

- **Le décodage seul.** Il se déduit (service − transfert), en moyennes. Aucune
  distribution du décodage n'existe tant que les récupérateurs ne le chronomètrent pas.
- **Le transfert par niveau et par classe du budget.** `tuile_tiles_fetch_seconds` est
  étiqueté par `source` et `kind` (maillage ou image), pas par niveau.
- **La résolution fine.** Les temps sont ceux des pas : l'atterrissage d'une charge est vu au pas
  suivant, donc le service est majoré du retard de la boucle (`tuile_arrival_wait_seconds`) et
  arrondi au pas. Sous ~16 ms, un chargement local ne se distingue pas de zéro.
- **Le téléversement d'un préchargement** n'est pas un téléversement : il attend d'être livré
  (peut-être longtemps). Il est compté, mais son sens est « décodé puis livré », à lire à part. Les
  copies décodées gardées plus de 60 s sans être dessinées sont oubliées au-delà de 8 192 suivies.
- **Un démarrage que l'horloge de file n'a jamais vu classé** (il ne devrait pas y en
  avoir : `update_jobs` classe une ressource dans le pas même où elle démarre) n'entre pas
  dans l'histogramme de file plutôt que d'y compter pour zéro.
- **La prédiction** (diagramme de fiabilité de `p`, NIS par canal) et `T_détection` de la
  ligne M1 du plan : non traités ici, cette PR couvre les temps de chargement et le rythme
  des besoins, dont dépend le dimensionnement de la réserve.
- **Le web (wasm)** : le code est le même et sans horloge propre, mais aucune vérification
  dans un navigateur n'a été faite.
- **Les sessions réelles.** Aucun chiffre de session n'est donné ici : cette PR livre
  l'instrument. Les distributions réelles se lisent sur le viewer, avec les requêtes ci-dessus.

## Coût et invariance

- `budget_sim` : les quatre condensés (`still`, `turn`, `zoom`, `back-and-forth`) et la suite
  complète en release (79 tests) passent sans toucher `goldens.txt` ni `pattern_goldens.txt`.
  Un seul réglage : le cliquet mémoire `bytes-per-tracked-resource-after-shrinking`
  passe de 785 à 786 (l'horloge de file garde une table de hachage, qui rend sa place quand
  la file se vide).
- Coût sur `budget_decide` (percentiles par appel, p50 en µs, `before` = `origin/main`,
  `after` = cette PR ; relevé le moins chargé de cinq alternances, charge 12 ; les autres
  sont bruités par la charge du Mac, 30 à 110) :

  | scénario | avant | après |
  |---|---|---|
  | still | 30,0 | 29,0 |
  | still-full | 412 | 407 |
  | motion | 562 | 523 |
  | pressure | 788 | 602 |

  Dans le bruit : l'horloge de file est tenue là où l'ensemble du travail change
  (`update_jobs`), pas parcourue à chaque pas. Une première version qui parcourait toutes
  les tâches à chaque pas coûtait +30 à +45 % ; elle a été abandonnée.
- Le champ `NeedSet::ring` garde son nom (API existante) ; cette PR n'ajoute ni métrique ni
  étiquette qui le porte : les natures sont `need` et `prefetch`.
