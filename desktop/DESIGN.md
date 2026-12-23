# How a page is built

A page should be understood at a glance, and be calm and precise when you look
closer. The mark, the letters and the colors are in
[`brand/README.md`](../brand/README.md). These are the rules for everything else.

1. **One question per page.** Say it in one sentence before you draw. Its answer
   comes first and is the largest thing there. All else is smaller, lower or one
   press away.
2. **Three levels.** The answer, the head of a section, the row. In a row one part
   is strong: the name. The rest is softer and of one size. If two things shout,
   one of them is wrong.
3. **Space groups, lines divide.** What does not belong together stands at least
   twice as far apart as what does. A line only parts the rows of one list. No box
   in a box, no card around a single thing.
4. **Few edges.** Names begin at one left edge, numbers end at one right edge, and
   all rows of a list are equally high. A mark has a column of its own. It stays
   empty in a row without one.
5. **One filled button in the window.** It is New job in the bar, the main action of
   the dialog in front, or on Home the first answer to what waits for a person. What
   a page offers itself has an outline or is a link. What cannot be taken back stands
   apart.
6. **Color means something.** Dye is what you chose, what you can press and what
   works right now. Green, amber and red are states and never come without a word.
   A maker's color is in its mark and its thread. The rest is ink on paper.
7. **The same thing looks the same everywhere**, with its parts in the same order:
   mark, name, what it does, number, time. Use the component there is or extend
   it. Never copy it.
8. **Few words.** A name is the one a person knows, never an ID or a state from the
   code. No sentence repeats its head. A number has a unit and only the digits a
   decision needs. A time is "in 2 hours" or "for 4 minutes".
9. **What matters now comes first**: what needs a person, what works, what came
   out, what is left. Never the alphabet. What is true for many rows is said once,
   above them.
10. **More on demand.** Pointing at something explains it, a press opens it. Nothing
    a person has to know is only there.
11. **Every state is drawn.** Nothing yet: a line and the next step. Loading: the last
    that is known, and nothing jumps. Wrong: what, why, and what to do. One row, 300
    rows, and long names.
12. **Movement answers or informs.** It follows a press or shows that something
    works. It never makes anyone wait, and is gone with reduced motion.

## Measures

| | |
| --- | --- |
| Text | 13 px, small text 12, a head 16, a figure or the name of a page 22, the answer from 28. Spool's letters start at 22. |
| Weight | 430. A name and what you press 550, a head 630. |
| Contrast | 4.5 to 1, for soft text too. From 24 px, 3 to 1. |
| Line | At most 72 letters. |
| Texts in one line | Never touch: 4 px between them, or a space. No dot between two facts: a comma, a column or room. |
| Icons, marks | An icon 16 px, a mark 20, or 24 beside a dialog's name. In small text both 12 or 16. |
| Tips | Write a `title`, `src/Tip.tsx` draws it. The first line is the name, each further line a fact, `NN% left` gets a bar, `aria-keyshortcuts` shows its key. For more than words, spread `useTip`. Never build another one. |
| Movement | All of it is in `src/motion.css` and `src/motion.tsx`. `--fast` for an answer, `--move` for what goes somewhere, `--slow` for what opens. A list in `Slide` moves its rows to their new places, and `Count` shows which way a number went. No other time, no movement without a cause, and none with reduced motion. |
| Text size | A person chooses 90, 100, 115 or 135%, and the window enlarges everything. The smallest window then has 585 px, and nothing may be cut in it. |
| Distance | 4, 8, 12, 16, 24, 32, 48 or 64 px. 1 or 2 may correct what the eye sees. |
| To press | At least 28 px high. 44 on a phone. |
| To try | 900 px wide and very wide, a phone of 320, text at 200%, only the keyboard, light, dim and dark. |

[`tests/design.spec.ts`](tests/design.spec.ts) measures every view and says what to
change. It also holds how often each view still breaks a rule. Such a number only goes
down: when you repair something, write the lower one.

## Look at your own work

This takes a picture of every view, wide and narrow, light and dark, in a made-up
factory. Do it before and after, and send both.

```sh
cd desktop
npx vite build && SPOOL_PICTURES=/tmp/after npx playwright test tests/design.spec.ts
```

Then ask, in this order:

- What do I see first, and is it the answer? Blur the picture. Is the largest dark
  thing the right one?
- What can go without anybody missing it?
- Which two things look alike and are not? Which are alike and do not look it?
- Where does the eye jump?
- What does the best page you know for this do better?
