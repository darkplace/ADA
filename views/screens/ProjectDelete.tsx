import { snapshot, t } from "../store";
import {
  cancelProjectDelete,
  confirmProjectDelete,
  deleteProjectBusy,
  deleteProjectError,
  deleteProjectTarget,
} from "../projectview";
import { ConfirmDialog } from "../ui/overlays";

/**
 * Delete project asks first, as the legacy `ConfirmDialog` does: the name of the project inside the
 * sentence of what goes with it, the safe action focused and the action that deletes. The dialog is
 * the only place that posts the deletion, and it stays open with the shell's reason when the shell
 * refuses (a task of the project is still alive).
 */
export function ProjectDeleteDialog() {
  // The dialog's content is torn down after the target goes back to null, so it reads values, not rows.
  const project = () => snapshot().projects.find((row) => row.id === deleteProjectTarget());
  const name = () => project()?.name ?? "";
  return (
    <ConfirmDialog
      open={deleteProjectTarget() !== null}
      accessibilityLabel="delete-project-dialog"
      title={t("project.delete")}
      icon="Trash2"
      message={t("project.deleteConfirm").replace("{name}", name())}
      messageAccessibilityLabel="delete-project-body"
      error={deleteProjectError() ?? undefined}
      errorAccessibilityLabel="delete-project-error"
      confirmLabel={t("common.delete", "projectDelete")}
      confirmIcon="Trash2"
      confirmAccessibilityLabel="delete-project-confirm"
      cancelAccessibilityLabel="delete-project-cancel"
      destructive
      busy={deleteProjectBusy()}
      activeWhen={() => deleteProjectTarget() !== null}
      onConfirm={confirmProjectDelete}
      onCancel={cancelProjectDelete}
    />
  );
}
