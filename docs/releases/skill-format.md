# Skill file format and limits

The [Linux skill catalog](skills.md) reads this literal subset of Markdown frontmatter.

```text
---
name: check
description: Review the assigned evidence.
disable-model-invocation: true
kernel: kaji-rust/1
---
Read the supplied evidence before answering.
```

- Match `name` to the directory. Labels, names, and header keys allow up
  to 64 lowercase ASCII letters or digits with single internal hyphens.
- Use a literal `---` line on each side of up to 16 unique `key: value`
  fields. Supply `name`, `description`, and a nonblank body. Values have
  at most 256 bytes, start with a letter or digit, and have no trailing
  whitespace, controls, colons, or hash signs. Use plain single-line
  values. Quoted scalars and nested YAML are unsupported.
- **Omitting `disable-model-invocation` makes the skill eligible for
  discovery by other actors.** Use `true` to restrict selection to the
  operator. The only other accepted value is `false`.
- Omit `kernel` for general instructions or set it to `kaji-rust/1`.
  Other kernels and unfamiliar fields remain visible in the inventory
  with `supported` set to false. Kaji refuses to expand them.
- Enable up to eight canonical absolute roots and 128 skills in total.
  Each skill allows 32 entries including directories, four nested directory
  levels, and 64 KiB of UTF-8 text without NUL bytes. The 8 KiB limit on
  `SKILL.md` includes the header. Each path component inside a skill allows
  up to 128 ASCII letters, digits, dots, underscores, or hyphens. Hidden
  entries, links, and special files invalidate the entire scan.
- Use the [Linux filesystems supported by scan](profiles.md#scan-staged-files).
  Keep roots stable during discovery. Kaji rechecks file and directory
  identities before returning the catalog. These checks cannot provide an
  atomic snapshot across roots.
