import type { TaskWorkflow } from "./live-contract";

const workflows: Record<number, TaskWorkflow> = {
  42: {
    schema: {
      name: "hivetask-rpi",
      artifacts: ["research.md", "plan.md", "implementation.md", "review.md"],
      skills: ["hivetask-rpi", "data-review"],
    },
    documents: [
      {
        name: "research.md",
        state: "bound",
        artifactId: "monthly-report",
        revision: "2",
      },
      {
        name: "plan.md",
        state: "bound",
        artifactId: "monthly-plan",
        revision: "1",
      },
      { name: "implementation.md", state: "unwritten" },
      { name: "review.md", state: "unwritten" },
    ],
    disabledSkills: [],
    hostSkills: [
      { name: "hivetask-rpi", status: "loaded" },
      { name: "data-review", status: "missing" },
    ],
  },
  37: {
    schema: {
      name: "markdown-audit",
      artifacts: ["check.md", "notes.md"],
      skills: ["markdown-reader", "hivetask-rpi-lite"],
    },
    documents: [
      {
        name: "check.md",
        state: "bound",
        artifactId: "markdown-check",
        revision: "1",
      },
      { name: "notes.md", state: "restricted" },
    ],
    disabledSkills: ["hivetask-rpi-lite"],
    hostSkills: [],
  },
  28: {
    schema: {
      name: "hivetask-rpi-lite",
      artifacts: ["plan.md", "result.md"],
      skills: ["hivetask-rpi-lite"],
    },
    documents: [
      { name: "plan.md", state: "unwritten" },
      {
        name: "result.md",
        state: "bound",
        artifactId: "workspace-check",
        revision: "1",
      },
    ],
    disabledSkills: ["hivetask-rpi-lite"],
    hostSkills: [],
  },
};

export function demoWorkflow(number: number) {
  return workflows[number] ?? null;
}
