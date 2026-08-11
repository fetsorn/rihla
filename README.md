<div align="center">

part of the [ontonomy](https://norcivilianlabs.org) software suite

AGPL-3.0. Anton Davydov.

</div>

# rihla

You've been using csvs and now you have fifty datasets. You want to
share some data with a friend, but you can't hand over the whole
thing. So you need to spin off a part and keep it in sync. 
That's called filtered replication.

rihla lets datasets communicate with each other and keeps their
conversation in bounds of a query.

## What happens

A dataset has seven blocks. Another should have three of them.

```
  cluster                         shard
 ┌──────────────────────┐
 │ grandpa  grandma     │
 │    └──┬──┘           │
 │      dad    uncle    │
 │              └─cousin│
 └──────────────────────┘

  query: grandpa, grandma, dad

  rihla remote add cluster <url> -q ancestors.json
  rihla pull cluster

  cluster                         shard
 ┌──────────────────────┐       ┌────────────────┐
 │ grandpa  grandma     │  ───► │ grandpa grandma│
 │    └──┬──┘           │       │    └──┬──┘     │
 │      dad    uncle    │       │      dad       │
 │              └─cousin│       └────────────────┘
 └──────────────────────┘
```

The shard edits grandma's birthdate. The cluster edits it too,
differently. On the next pull, both values land in the tablet
and rihla marks the disagreement:

```
  rihla pull cluster
  +1 -0
  resolve: person-birthdate grandma

  rihla resolve
    person-birthdate grandma: 1933-02-02 | 1934-02-02
```

Edit the tablet, then tell rihla the matter is settled:

```
  rihla resolve person-birthdate grandma
```

A query file names the topic, a JSON object or array:

```json
[
  { "_": "person", "person": "^grandpa$" },
  { "_": "person", "person": "^grandma$" },
  { "_": "person", "person": "^dad$" }
]
```

## Implementations

- [rs/](rs/) Rust (library + CLI)
- js/ planned (library for web)
