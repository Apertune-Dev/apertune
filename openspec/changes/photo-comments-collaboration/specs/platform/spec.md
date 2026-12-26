## MODIFIED Requirements

### Requirement: Application Settings Profiles

The system SHALL support saving the complete application configuration as
named, switchable settings profiles. A profile SHALL capture all
application-level settings across all modules, except settings explicitly
identified as local to one user or computer, including the Collaboration
display name.

#### Scenario: Save settings profile
- **WHEN** a user saves the current configuration as profile "Retouching Studio"
- **THEN** the profile SHALL capture: theme, panel/dock layout, keyboard
  shortcuts, default module, import defaults (destination, mode, organize by
  date), export defaults (format, quality, destination), and all other
  application-level settings except explicitly local or private settings
- **THEN** the profile SHALL NOT capture the Collaboration display name
- **THEN** the profile SHALL appear in the settings profile selector

#### Scenario: Switch settings profile
- **WHEN** a user switches from profile "Retouching Studio" to "Culling"
- **THEN** all application settings SHALL update immediately to match the
  new profile, except explicitly local or private settings
- **THEN** the current Collaboration display name SHALL remain unchanged
- **THEN** open images and their edit graphs SHALL NOT be affected
- **THEN** the catalog SHALL NOT be changed
- **THEN** the user SHALL be able to get the previous settings back

#### Scenario: Change settings while a profile is used
- **WHEN** a user changes a setting after switching to a profile
- **THEN** the profile SHALL stay as it is and be shown as changed
- **THEN** the user SHALL be able to save the change in the profile

#### Scenario: Export settings profile
- **WHEN** a user exports a settings profile as a `.lumprofile` file
- **THEN** another user SHALL be able to import it
- **THEN** compatible settings SHALL be applied; incompatible ones SHALL be
  reported (e.g. file paths that don't exist on the target machine)
- **THEN** the file SHALL NOT contain settings for backups, references to API
  keys, the permission to send photos to other computers, or the Collaboration
  display name

#### Scenario: Default profile on startup
- **WHEN** a user sets a profile as the default
- **THEN** the application SHALL start with that profile's settings, except
  explicitly local or private settings
- **THEN** the default profile SHALL persist across restarts

#### Scenario: Profile-scoped vs. catalog-scoped settings
- **WHEN** a settings profile is applied
- **THEN** application-level settings (UI, defaults, shortcuts) SHALL change,
  except explicitly local or private settings
- **THEN** catalog-level data (images, edits, collections, keywords) SHALL
  NOT change
- **THEN** image-level data (ratings, labels, edit graphs) SHALL NOT change
