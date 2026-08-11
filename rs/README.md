# rihla/rs

```
cargo install --git https://codeberg.org/norcivilianlabs/rihla
```

Requires git on PATH. Depends on [csvs](https://codeberg.org/fetsorn/csvs).

## CLI

```
rihla init
rihla remote add <name> <url> -q <query.json>
rihla remote add <name> <url> -q <query.json> --synced
rihla remote list
rihla pull [<remote>]
rihla pull [<remote>] --force
rihla pull [<remote>] --engine requery
rihla status
rihla resolve
rihla resolve <tablet> <key>
rihla resolve --all
```

`pull` defaults to the only remote when just one is configured.

`--synced` sets the base to the current local state, for when the
remote was carved from this dataset (or vice versa) and they already
agree.

Two evaluation engines for `pull`:

- `--engine naive` full recompute, always correct, cost follows the dataset
- `--engine requery` delta-driven, requeries only the keys the source diff touched

## Example

You have a family dataset with everyone in it. You want to
split off a dataset with just dad's ancestors for a friend.

```sh
# the full dataset
$ ls ~/family/csvs/
_-_.csv  person-birthdate.csv  person-father.csv  person-mother.csv

$ cat ~/family/csvs/person-birthdate.csv
cousin,1990-04-04
dad,1960-01-01
grandma,1932-02-02
grandpa,1930-01-01
uncle,1962-03-03

# make an empty dataset for the friend
$ mkdir -p ~/for-friend/csvs
$ cp ~/family/csvs/_-_.csv ~/for-friend/csvs/
$ cp ~/family/csvs/.csvs.csv ~/for-friend/csvs/
$ cd ~/for-friend && git init && git add -A && git commit -m "empty"

# write a query: dad and his ancestors
$ cat > ancestors.json << 'EOF'
[
  { "_": "person", "person": "^dad$" },
  { "_": "person", "person": "^grandpa$" },
  { "_": "person", "person": "^grandma$" }
]
EOF

# point the friend's dataset at the family and pull
$ rihla remote add family ~/family -q ancestors.json
$ rihla pull
+5 -0

$ cat ~/for-friend/csvs/person-birthdate.csv
dad,1960-01-01
grandma,1932-02-02
grandpa,1930-01-01

$ git add -A && git commit -m "pulled ancestors"
```

Later someone corrects grandma's birthdate in both datasets,
differently:

```sh
# in ~/family: grandma -> 1933-02-02
# in ~/for-friend: grandma -> 1934-02-02
$ rihla pull
+1 -0
resolve: person-birthdate grandma

$ rihla resolve
person-birthdate grandma: 1933-02-02 | 1934-02-02

# edit the tablet, pick the right date, then:
$ rihla resolve person-birthdate grandma
```
