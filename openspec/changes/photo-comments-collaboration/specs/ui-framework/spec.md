# Delta: UI Framework

## ADDED Requirements

### Requirement: Photo Comment Editor

The Library details panel SHALL show a comment editor when exactly one non-video photo is selected.
It SHALL list author, UTC creation time, and multiline body, oldest first, and provide controls to
add, edit, and confirm deletion. The editor SHALL identify the current Collaboration name, reload
on selection and library changes, validate blank input, and explain that multiple selection and
videos are not editable in this increment.

#### Scenario: Read and add
- **WHEN** a user selects one commented photo and enters a new multiline comment
- **THEN** the thread SHALL show existing comments and the current Collaboration name
- **THEN** Add SHALL persist the new comment and display it in the thread

#### Scenario: Edit and confirmed delete
- **WHEN** a user chooses Edit or Delete on a comment
- **THEN** editing SHALL provide Save and Cancel controls for the body
- **THEN** deletion SHALL require inline confirmation before changing the thread

#### Scenario: Selection changes
- **WHEN** the selection changes to another photo, several photos, or a video
- **THEN** the editor SHALL load the newly selected photo's thread or explain that editing is unavailable
- **THEN** a draft or error from the previous photo SHALL NOT be applied to the new selection

### Requirement: Collaboration Identity Settings

The Settings window SHALL provide a Collaboration page where the user edits the display name used
for new comments. The initial value SHALL come from the OS account name with a nonempty fallback.
The page SHALL provide validated Save name and Reset to OS name actions. Changing the name SHALL
NOT rewrite existing comments, and the identity SHALL be excluded from settings profiles and
exported profile files. The name SHALL be attribution, not an authenticated identity.

#### Scenario: Default and reset
- **WHEN** no Collaboration name has been saved or the user chooses Reset to OS name
- **THEN** the name SHALL default to the available OS account name or a nonempty fallback
- **THEN** new comments SHALL use that name

#### Scenario: Edit identity
- **WHEN** a user saves a valid different name
- **THEN** the trimmed name SHALL persist across application restarts
- **THEN** existing comment authors SHALL remain unchanged and new comments SHALL use the new name

#### Scenario: Invalid or shared identity
- **WHEN** a user tries to save a blank, overlong, or control-character name
- **THEN** the previous valid name SHALL remain active and the draft SHALL show the validation error
- **THEN** settings profiles and exported profile files SHALL NOT contain the Collaboration identity
