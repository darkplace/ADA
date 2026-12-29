// The Settings vocabulary lives in `ui/` (change `ui-native-kit`). This module stays as the import
// the pages were written with; it defines nothing, and the page tabs are the kit's `SegmentedTabs`
// (native `Tabs`/`Tab`), never a local copy.
export { Badge, Fact, Kicker, Note, Row, SectionCard as Card, Stat, type BadgeTone, type Status } from "../../ui/surfaces";
export { Bars, type BarItem } from "../../ui/data";
export { ChipGroup as Choices, CommitField, SegmentedTabs, Switch, SwitchRow, type Option } from "../../ui/inputs";
export { Icon, fmt, type MarkName } from "../../ui/kit";
