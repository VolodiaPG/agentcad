#!/bin/sh
# Writes texts/NAMESPACE.blood from the files of data/NAMESPACE, because Blood can't read a file into the program
# when it builds it. data/viewer.texts/page.html becomes the constant viewer.texts.PAGE_HTML.
set -eu
cd "$(dirname "$0")"
mkdir -p texts
for folder in data/*/; do
  namespace=$(basename "$folder")
  {
    echo "namespace $namespace"
    for file in "$folder"*; do
      name=$(basename "$file" | tr 'a-z.' 'A-Z_')
      printf '\npub const %s: str = r####"' "$name"
      cat "$file"
      printf '"####\n'
    done
  } > "texts/$namespace.new"
  if cmp -s "texts/$namespace.new" "texts/$namespace.blood"; then rm "texts/$namespace.new"; else mv "texts/$namespace.new" "texts/$namespace.blood"; fi
done
