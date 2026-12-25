import { by, copy, reveal } from "./common";

const item = by("item"), view = by("view"), turn = by<HTMLButtonElement>("turn");
by<HTMLButtonElement>("copy").onclick = (e) => void copy(e.currentTarget as HTMLButtonElement, by("words").textContent!);
void reveal();

// The 3D view and the model are only fetched by people who want to see them.
turn.onclick = async () => {
  turn.disabled = true;
  turn.textContent = "Getting the model";
  const live = Object.assign(document.createElement("div"), { className: "live" });
  try {
    const { Scene } = await import("../src/studio-scene");
    live.style.visibility = "hidden";
    view.append(live);
    const scene = new Scene(live);
    scene.setColour(item.dataset.colour!);
    await scene.load("model.stl");
    if (item.dataset.painted === "yes") scene.setPaint(await (await fetch("paint.json")).json());
    live.style.visibility = "";
    view.querySelector("img")!.hidden = turn.hidden = true;
    matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => scene.theme());
  } catch {
    live.remove();
    turn.disabled = false;
    turn.textContent = "That did not work. Try again";
  }
};
