// Package interaction defines the inputs consumed by the realtime adapters.
package interaction

// Definition is a turn's provider-neutral instructions and offers. Revision
// identifies the owner definition captured by the admitted route. Offers are
// model inputs; the route still authorizes the resulting proposals.
type Definition struct {
	Revision            string
	Instructions        string
	Tools               []map[string]any
	End, Clock, Program bool
	LocalProposals      map[string]ProposalCategory
}

type ProposalCategory uint8

const (
	ConversationProposal ProposalCategory = iota + 1
	OperationalProposal
)

// TurnContext supplies the admitted definition. The offer flags apply to
// the separate application offers authorized for this route.
type TurnContext struct {
	Definition
	Registered, AllowApplicationOffers             bool
	First, AllowEnd, AllowConditions, AllowProgram bool
}
