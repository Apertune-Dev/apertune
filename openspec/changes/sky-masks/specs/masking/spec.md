# Masking Spec Changes

## REMOVED Requirements

### Requirement: AI Sky Masking

**Reason:** It expected an AI provider. "Masks of the Sky" works without one.

## ADDED Requirements

### Requirement: Masks of the Sky

The system SHALL find the sky above the horizon with one click, and SHALL select it as the mask of a layer. It SHALL
work without a network connection, a download, or a provider that the user has to configure.

#### Scenario: Darken the sky
- **WHEN** a user clicks "Sky" on a landscape photo
- **THEN** the mask SHALL cover the sky with its clouds, and SHALL leave out what stands in front of it
- **THEN** the mask SHALL be editable with other areas, such as a brush

#### Scenario: Reflection in a lake
- **WHEN** a photo shows the sky and its reflection in water
- **THEN** the mask SHALL cover the sky above the horizon, and SHALL NOT cover the reflection

#### Scenario: Photo that was turned
- **WHEN** a user turned a photo by 90 degrees to make it upright
- **THEN** the system SHALL search for the sky at the top of the upright photo

#### Scenario: No sky
- **WHEN** a user clicks "Sky" for a photo without sky
- **THEN** the system SHALL say so, and SHALL NOT change the layers

#### Scenario: Same edits for another landscape
- **WHEN** a layer template with a mask of the sky is used in another photo
- **THEN** the system SHALL search for the sky in that photo
- **THEN** the layer SHALL be hidden if there is none
