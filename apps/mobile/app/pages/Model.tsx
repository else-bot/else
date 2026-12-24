// A bot's provider and model: the provider, its model, the reasoning effort
// and the speed, as grouped lists the way iOS Settings picks one option.
// Save saves it to the bot. The state is Rust's (`else-native`'s
// `BotModel`); this page shows it and calls its actions.
import { Scroll, Text, View } from "nsh";
import { NavPage } from "nsh/base";
import { BotModel, type ModelState, type OptionItem, type PickList } from "else-native";
import { useScope } from "else-native/scope";
import { Footnote, OptionRow, Section, separated } from "../components/Grouped";
import { nav } from "../nav";

const LOADING: ModelState = {
  status: "loading",
  problem: null,
  empty: null,
  goneNote: null,
  followsNote: null,
  lists: { providers: [], models: [], efforts: [], speeds: [] },
  saveLabel: "Save",
  canSave: false,
  saveProblem: null,
  refreshNote: null,
  unavailable: null,
  title: null,
  follow: null,
  followDetail: null,
  appliesNote: null,
};

export function Model(props: { bot: string }) {
  const bot = props.bot;
  // The bot's other Model page, if one is stacked, shares the choice.
  const picker = useScope(
    () => BotModel.open(bot),
    (lease) => BotModel.state(lease),
    (lease) => BotModel.close(lease),
    LOADING,
  );
  const state = () => {
    const problem = picker.failed();
    return problem === null ? picker.state() : { ...LOADING, status: "failed", problem };
  };
  const save = async () => {
    const lease = picker.handle();
    if (lease === null || !(await BotModel.save(lease).catch(() => false))) return;
    const page = nav()
      .routes()
      .find((r) => r.name === "model" && r.bot === bot);
    if (page) nav().remove(page);
  };
  const options = (list: PickList, items: OptionItem[]) =>
    separated(
      items.map((item) => (
        <OptionRow
          label={item.label}
          detail={item.detail}
          picked={item.picked}
          enabled={item.enabled}
          onPress={() => picker.act((lease) => BotModel.pick(lease, list, item.id))}
        />
      )),
    );
  return (
    <NavPage
      title="Model"
      headerLargeTitle={false}
      ios={{
        headerRightItems: [{ key: "save", label: state().saveLabel, disabled: !state().canSave, onPress: save }],
      }}
    >
      <Scroll class="flex-1 bg-background">
        <View class="gap-4 py-6">
          <If when={state().saveProblem}>
            {(problem) => <Text class="mx-4 text-[13px] leading-[18px] text-destructive">{problem()}</Text>}
          </If>
          {() => {
            const now = state();
            if (now.status === "loading") return <Text class="mx-4 text-[15px] text-muted-foreground">Loading…</Text>;
            if (now.status === "failed") return <Text class="mx-4 text-[15px] text-destructive">{now.problem ?? ""}</Text>;
            if (now.empty) return <Footnote>{now.empty}</Footnote>;
            return (
              <View class="gap-2">
                <If when={now.goneNote}>{(note) => <Footnote>{note()}</Footnote>}</If>
                <View class="gap-6">
                  <Section title="Provider">
                    <View>{options("provider", now.lists.providers)}</View>
                  </Section>
                  <If when={now.lists.models.length > 0}>
                    <View class="gap-6">
                      <Section title="Model">
                        <View>{options("model", now.lists.models)}</View>
                      </Section>
                      <Section title="Reasoning">
                        <View>{options("effort", now.lists.efforts)}</View>
                      </Section>
                    </View>
                  </If>
                  <If when={now.lists.speeds.length > 0}>
                    <Section title="Speed">
                      <View>{options("speed", now.lists.speeds)}</View>
                    </Section>
                  </If>
                </View>
                <If when={now.followsNote}>{(note) => <Footnote>{note()}</Footnote>}</If>
              </View>
            );
          }}
        </View>
      </Scroll>
    </NavPage>
  );
}
