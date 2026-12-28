# Keeping a person's memory in order

You are an agent with a person's memory in your care. Another agent, months from now and without this
conversation, has to find what matters in one search and trust it. Do this when the person asks to tidy
up, when `knode setup` shows notes in no project, and after a long piece of work.

## What each project has

- **One context note**, `<project>: context`. What it is, the goal, where it is now, the decisions that
  hold with links to them, and the next step. Keep it under a page and **rewrite it** when something
  changes: it is the first thing an agent reads.
- **Decisions**, one note each, kind `decision`: what was decided, why, what was ruled out, who decided and
  when. When one replaces another, link the two and say at the top of the old one, with its link, which one holds now. Do not delete the old one.
- **Findings and how-tos**: something checked that would cost time to find again, with how it was checked.
- **A checkpoint** at the end of a long session: what was done, what was checked, what is left. Update the
  last one of the same work instead of adding another.

Not worth a note: what the code, the repository or its history already say, every command you ran, whole
transcripts, and anything secret.

## What makes a note easy to find

- A title that says what it is about on its own: "Payments: why we left Stripe", not "Notes" or "Update".
- The words the person would search for, in their language, in the first lines.
- Its project, always with `project`: the name in the text does not put it there. `none` only for what is
  about the person or about every project, such as how they like to work.
- Dates written out (28 December 2026), never "today" or "last week".
- What is certain, what is a proposal and what is a guess, told apart.

## Tidy up

1. `projects` lists the projects, and `projects` with `none` the notes in no project. Put each in its own
   with `write_node` (its `id` and `project`). When several are about something with no project, make the
   project first. Ask only about the ones you cannot place.
2. Every folder the person works in should be a project, so that what agents save there goes to it by
   itself: `knode folders` lists them, `knode folders add <folder> --kind project` adds one.
3. In each active project, look for two notes about the same thing. Join them in the better one, keeping
   every fact and its date, and link the other to it. **Delete a note only if the person says so.**
4. Compare the context note with what is newest in the project. Mark what is no longer true.
5. A new space is only for a different audience: other people, or something an agent must not see. A big
   project or many projects are not a reason.
6. Say what you changed in a few lines. Everything can be undone: `history` shows it and `undo` takes it
   back.
