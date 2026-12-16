Inter 4.1 by The Inter Project Authors, <https://github.com/rsms/inter>, under the SIL Open Font
License in `Inter-LICENSE.txt`.

The files are subsets without Inter's private-use glyphs, because those hide the Phosphor icons
that share their code points:

```sh
for weight in Regular SemiBold; do
  pyftsubset "Inter-$weight.ttf" --layout-features='*' --output-file="assets/fonts/Inter-$weight.ttf" \
    --unicodes=U+0020-024F,U+0370-03FF,U+2000-206F,U+20AC,U+2122,U+2190-2193,U+2212,U+2260-2265
done
```
