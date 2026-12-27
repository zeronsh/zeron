# Creating a folder in New project

New project (⌘⇧N) can make the project's folder, on this computer or another
one, instead of only adding a folder that already exists.

## Using it

1. In New project, choose a device, then **Home** or a drive, and go into the
   folder the project should live in.
2. Choose **New folder…**, under **Add this folder**.
3. Type the name and press Enter on **Create folder "name"**.

Zeron makes the folder, adds it as a project and opens a new chat in it. It
doesn't run `git init`.

Typing a new name in the folder's own search box offers the same row, without
opening New folder first.

| Typed | Offered |
|---|---|
| A name nothing in this folder has | Create folder "name" |
| The name of a folder here, in any case | That folder: under **Already here** on the New folder page, among the matches in the search box |
| The name of a file here, `.` or `..`, or a name with `/` or `\` | No Create row |
| A path (`~/code`) or a git address, in the search box | Go to, or Clone, as before |

The search box offers Create from two characters, as the palette's search
starts there. The New folder page offers it from one.

If the folder can't be made, a toast says why and no project is added.

## The engine

`CreateFolder { parent, name }` answers `{ path }`. It's forwarded to the
device named by `targetDeviceId`, like `ListFolders`, so that device needs an
engine that has it.

It makes one folder inside one that exists. It refuses:

- a `name` that isn't a single path component (`a/b`, `..`, an absolute path);
- a `parent` that's relative or isn't a folder: missing parents aren't made;
- a name that's taken, by a file or a folder. What's there isn't touched.

It gives up after 6 seconds, as listing a folder does, so a disk that hangs
doesn't hold the palette. The code is `Repos::create_folder` in
`crates/engine/src/repos.rs`.

`projects.create_folder` is the interface's action for it
(`apps/zgx/src/projects.rs`). A template in preview can't call it, as with
`projects.clone`.

## The palette

The pages are in `apps/zgx/ui/screens/shell/add_project.luau`. They use two
fields of `ds/command_palette.luau`:

- `Item.last`: a searched item that stays below every match. Without it a loose
  match ("atls" for `atlas`) ranks under Create, and Enter makes a folder
  nobody wanted.
- `Page.search_from`: how many characters start a page's search (2 if unset).

## Tests

- `crates/engine/src/repos.rs`: `create_folder_makes_one_new_folder_where_the_user_is`.
- `crates/engine/tests/device_routing.rs`: `target_device_id_routes_over_the_relay`
  makes a folder on the other device.
- `apps/zgx/ui/tests/new_project.test.luau`: the New folder page, the search
  box, a refusal, the names not offered, and Create staying last.
